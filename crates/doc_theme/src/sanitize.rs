//! Keeping a theme's values in ranges the app can draw: a theme file can set any number, but a
//! zoom of 0.02, text 5,000 points high or a blur of a million points only makes the app
//! unusable. [`Tokens::sanitize`] pulls every value back into its range after a theme is worked
//! out, and says what it changed. Classic's values are all in range, so it changes nothing.

use crate::color::{Rgba, Source};
use crate::scale::{Gradient, GradientShape, MAX_GRADIENT_LAYERS, MAX_GRADIENT_STOPS, Shadow};
use crate::tokens::Tokens;
use crate::visit::Slot;

/// The range a number at `key` is kept in.
pub fn number_range(key: &str) -> (f32, f32) {
    let last = key.rsplit('.').next().unwrap_or(key);
    let typography = key.starts_with("typography.");
    if key == "typography.ui_scale" {
        (0.5, 3.0)
    } else if key.starts_with("glass.") && last.ends_with("blur") {
        // A Gaussian's deviation: past this a blur only costs more.
        (0.0, 64.0)
    } else if key == "glass.edge_width" {
        (0.0, 4.0)
    } else if last == "saturate" {
        (0.0, 3.0)
    } else if (typography && last == "size") || last.ends_with("font_size") {
        (6.0, 96.0)
    } else if typography && last == "line_height" {
        (6.0, 200.0)
    } else if last.ends_with("weight") {
        (100.0, 1000.0)
    } else if ["alpha", "fade", "mix"].iter().any(|w| last.contains(w))
        || last == "bounce"
        || last == "label_room"
    {
        (0.0, 1.0)
    } else if last == "duration" {
        (0.0, 10.0)
    } else if key.starts_with("radius.") || last.contains("radius") {
        (0.0, 999.0)
    } else if last.contains("offset") {
        (-100.0, 100.0)
    } else if last.contains("border_width") || key == "border_width" {
        (0.0, 32.0)
    } else if last == "icon" || last.ends_with("_icon") {
        // An icon's size.
        (0.0, 256.0)
    } else if key.starts_with("space.")
        || [
            "padding", "gap", "margin", "spacing", "indent", "inset", "gutter",
        ]
        .iter()
        .any(|w| last.contains(w))
    {
        (0.0, 256.0)
    } else {
        // Sizes, widths and heights, scales and counts.
        (0.0, 4000.0)
    }
}

/// The longest font family name kept.
const MAX_FONT_NAME: usize = 200;

fn clamp(v: f32, (lo, hi): (f32, f32)) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        lo.max(0.0).min(hi)
    }
}

/// `c` with every channel finite and in range, and its opacity 0–1.
fn sane_color(c: Rgba) -> Rgba {
    let unit = |v: f32| clamp(v, (0.0, 1.0));
    let source = match c.source {
        Source::Srgb8(rgb) => Source::Srgb8(rgb),
        Source::Oklch([l, ch, h]) => Source::Oklch([
            unit(l),
            clamp(ch, (0.0, 0.5)),
            if h.is_finite() { h } else { 0.0 },
        ]),
        Source::Linear(rgb) => Source::Linear(rgb.map(unit)),
    };
    Rgba {
        source,
        alpha: unit(c.alpha),
    }
}

fn sane_shadow(s: &Shadow) -> Shadow {
    Shadow {
        x: clamp(s.x, (-200.0, 200.0)),
        y: clamp(s.y, (-200.0, 200.0)),
        blur: clamp(s.blur, (0.0, 200.0)),
        spread: clamp(s.spread, (-200.0, 200.0)),
        color: sane_color(s.color),
        inset: s.inset,
    }
}

/// `g` drawable: a finite angle, its centre within a box's reach and radii up to four
/// boxes, its stops in 0–1 and in order, at most [`MAX_GRADIENT_STOPS`] of them.
fn sane_gradient(g: &Gradient) -> Gradient {
    let shape = match g.shape {
        GradientShape::Linear { angle } => GradientShape::Linear {
            angle: if angle.is_finite() {
                angle.rem_euclid(360.0)
            } else {
                180.0
            },
        },
        GradientShape::Radial { center, radius } => GradientShape::Radial {
            center: center.map(|v| clamp(v, (-1.0, 2.0))),
            radius: radius.map(|v| clamp(v, (0.0, 4.0))),
        },
    };
    let mut stops: Vec<(f32, Rgba)> = g
        .stops
        .iter()
        .take(MAX_GRADIENT_STOPS)
        .map(|&(t, c)| (clamp(t, (0.0, 1.0)), sane_color(c)))
        .collect();
    // In order, ties kept as written (a hard edge).
    let mut last = 0.0f32;
    for (t, _) in &mut stops {
        *t = t.max(last);
        last = *t;
    }
    Gradient { shape, stops }
}

/// How a number is shown in a message.
fn num(v: f32) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "a number too large to use".to_owned()
    }
}

impl Tokens {
    /// Pulls every value into a range the app can draw (see [`number_range`]; colours get
    /// finite channels and an opacity of 0–1, shadows a blur of at most 200 points). Returns
    /// `(key, what changed)` for each value it moved.
    pub fn sanitize(&mut self) -> Vec<(String, String)> {
        let mut changed = Vec::new();
        self.for_each_slot(|key, slot| match slot {
            Slot::Number(n) => {
                let range = number_range(key);
                let v = clamp(*n, range);
                if v != *n {
                    changed.push((
                        key.to_owned(),
                        format!(
                            "{} is out of range ({} to {}); using {}",
                            num(*n),
                            range.0,
                            range.1,
                            v
                        ),
                    ));
                    *n = v;
                }
            }
            Slot::Color(c) => {
                let v = sane_color(*c);
                if v != *c {
                    changed.push((key.to_owned(), "the colour is out of range".into()));
                    *c = v;
                }
            }
            Slot::OptColor(Some(c)) => {
                let v = sane_color(*c);
                if v != *c {
                    changed.push((key.to_owned(), "the colour is out of range".into()));
                    *c = v;
                }
            }
            Slot::Pair(Some([w, o])) => {
                let v = [clamp(*w, (0.0, 32.0)), clamp(*o, (-32.0, 32.0))];
                if v != [*w, *o] {
                    changed.push((
                        key.to_owned(),
                        "the width or offset is out of range (0 to 32, and -32 to 32)".into(),
                    ));
                    [*w, *o] = v;
                }
            }
            Slot::Shadows(list) => {
                let v: Vec<Shadow> = list.iter().map(sane_shadow).collect();
                if v != *list {
                    changed.push((
                        key.to_owned(),
                        "a shadow is out of range (offsets up to 200 points, blur 0 to 200)".into(),
                    ));
                    *list = v;
                }
            }
            Slot::Gradients(list) => {
                let v: Vec<Gradient> = list
                    .iter()
                    .take(MAX_GRADIENT_LAYERS)
                    .map(sane_gradient)
                    .collect();
                if v != *list {
                    changed.push((
                        key.to_owned(),
                        format!(
                            "a gradient is out of range (at most {MAX_GRADIENT_LAYERS} layers \
                             of {MAX_GRADIENT_STOPS} colours, positions 0 to 1 in order)"
                        ),
                    ));
                    *list = v;
                }
            }
            Slot::Font(Some(name)) if name.chars().count() > MAX_FONT_NAME => {
                changed.push((key.to_owned(), "the font name is too long".into()));
                *name = name.chars().take(MAX_FONT_NAME).collect();
            }
            _ => {}
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classic;

    #[test]
    fn classic_is_already_in_range() {
        for dark in [false, true] {
            let mut t = classic(dark);
            let changed = t.sanitize();
            assert!(changed.is_empty(), "{changed:?}");
            assert_eq!(t, classic(dark));
        }
    }

    #[test]
    fn values_out_of_range_are_pulled_in() {
        let mut t = classic(true);
        t.typography.ui_scale = 0.02;
        t.typography.editor.size = 0.0;
        t.typography.ui.weight = 5000.0;
        t.row.radius = 1e9;
        t.row.padding_x = -40.0;
        t.callout.fill_alpha = 7.0;
        t.button.sizes[2].height = f32::NAN;
        t.text.base = Rgba::oklcha(3.0, 9.0, f32::INFINITY, 4.0);
        t.elevation.raised[0].blur = 1e6;
        let changed = t.sanitize();
        assert_eq!(t.typography.ui_scale, 0.5);
        assert_eq!(t.typography.editor.size, 6.0);
        assert_eq!(t.typography.ui.weight, 1000.0);
        assert_eq!(t.row.radius, 999.0);
        assert_eq!(t.row.padding_x, 0.0);
        assert_eq!(t.callout.fill_alpha, 1.0);
        assert_eq!(t.button.sizes[2].height, 0.0);
        assert_eq!(t.text.base, Rgba::oklcha(1.0, 0.5, 0.0, 1.0));
        assert_eq!(t.elevation.raised[0].blur, 200.0);
        let keys: Vec<&str> = changed.iter().map(|(k, _)| k.as_str()).collect();
        for key in [
            "typography.ui_scale",
            "typography.editor.size",
            "row.radius",
            "row.padding_x",
            "text.base",
            "elevation.raised",
        ] {
            assert!(keys.contains(&key), "{key} in {keys:?}");
        }
        // Once in range, nothing moves again.
        assert!(t.sanitize().is_empty());
    }

    #[test]
    fn ranges_fit_their_keys() {
        assert_eq!(number_range("typography.ui_scale"), (0.5, 3.0));
        assert_eq!(number_range("typography.mono.size"), (6.0, 96.0));
        assert_eq!(number_range("radius.md"), (0.0, 999.0));
        assert_eq!(number_range("space.s4"), (0.0, 256.0));
        assert_eq!(number_range("field.focus_offset"), (-100.0, 100.0));
        assert_eq!(number_range("preview.prose_width"), (0.0, 4000.0));
        // The card panes' and the dashboard's own keys.
        assert_eq!(number_range("panel.gutter"), (0.0, 256.0));
        assert_eq!(number_range("panel.card_border_width"), (0.0, 32.0));
        assert_eq!(number_range("panel.card_radius"), (0.0, 999.0));
        assert_eq!(number_range("welcome.dashboard_gap"), (0.0, 256.0));
        assert_eq!(number_range("welcome.stat_font_size"), (6.0, 96.0));
        assert_eq!(number_range("welcome.stat_weight"), (100.0, 1000.0));
        assert_eq!(number_range("welcome.tile_icon"), (0.0, 256.0));
        assert_eq!(number_range("welcome.dashboard_width"), (0.0, 4000.0));
        assert_eq!(number_range("graph.label_room"), (0.0, 1.0));
        // Glass.
        assert_eq!(number_range("glass.blur"), (0.0, 64.0));
        assert_eq!(number_range("glass.editor_blur"), (0.0, 64.0));
        assert_eq!(number_range("glass.overlay_blur"), (0.0, 64.0));
        assert_eq!(number_range("glass.edge_width"), (0.0, 4.0));
        assert_eq!(number_range("glass.saturate"), (0.0, 3.0));
    }

    /// Glass can't be set past what draws: blurs past 64 points, a rim past 4, a gradient
    /// with stops out of order or past the edges.
    #[test]
    fn glass_is_kept_in_range() {
        let mut t = classic(true);
        t.glass.blur = 500.0;
        t.glass.overlay_blur = -3.0;
        t.glass.edge_width = 12.0;
        t.glass.saturate = f32::NAN;
        t.glass.page = vec![
            Gradient {
                shape: GradientShape::Linear {
                    angle: f32::INFINITY
                },
                stops: vec![(0.8, Rgba::WHITE), (0.2, Rgba::BLACK), (7.0, Rgba::WHITE)],
            };
            MAX_GRADIENT_LAYERS + 2
        ];
        t.glass.accent = vec![Gradient {
            shape: GradientShape::Radial {
                center: [9.0, -9.0],
                radius: [-1.0, 99.0],
            },
            stops: vec![(0.0, Rgba::WHITE); MAX_GRADIENT_STOPS + 4],
        }];
        let changed = t.sanitize();
        assert_eq!(t.glass.blur, 64.0);
        assert_eq!(t.glass.overlay_blur, 0.0);
        assert_eq!(t.glass.edge_width, 4.0);
        assert_eq!(t.glass.saturate, 0.0);
        assert_eq!(t.glass.page.len(), MAX_GRADIENT_LAYERS);
        assert_eq!(
            t.glass.page[0].shape,
            GradientShape::Linear { angle: 180.0 }
        );
        let at: Vec<f32> = t.glass.page[0].stops.iter().map(|s| s.0).collect();
        assert_eq!(at, [0.8, 0.8, 1.0], "in order, in 0 to 1");
        assert_eq!(
            t.glass.accent[0].shape,
            GradientShape::Radial {
                center: [2.0, -1.0],
                radius: [0.0, 4.0]
            }
        );
        assert_eq!(t.glass.accent[0].stops.len(), MAX_GRADIENT_STOPS);
        assert_eq!(changed.len(), 6, "{changed:?}");
        assert!(t.sanitize().is_empty());
    }

    /// A theme can't set the new keys out of range either: each is pulled back in.
    #[test]
    fn the_card_and_dashboard_keys_are_kept_in_range() {
        let mut t = crate::modern(true);
        t.panel.gutter = 3000.0;
        t.welcome.stat_font_size = 2.0;
        t.welcome.stat_weight = 5.0;
        t.welcome.tile_icon = 900.0;
        t.welcome.dashboard_gap = -4.0;
        let changed = t.sanitize();
        assert_eq!(t.panel.gutter, 256.0);
        assert_eq!(t.welcome.stat_font_size, 6.0);
        assert_eq!(t.welcome.stat_weight, 100.0);
        assert_eq!(t.welcome.tile_icon, 256.0);
        assert_eq!(t.welcome.dashboard_gap, 0.0);
        assert_eq!(changed.len(), 5, "{changed:?}");
        let mut m = crate::modern(false);
        assert!(m.sanitize().is_empty(), "Modern is in range");
    }
}
