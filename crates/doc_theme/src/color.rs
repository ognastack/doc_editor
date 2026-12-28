//! Colours as a theme writes them, and the WCAG contrast between them.
//!
//! An [`Rgba`] keeps the form it was written in (8-bit sRGB, OKLCH, or linear light), so the
//! UI layer converts each colour with the same function it always used and a built-in theme
//! renders bit for bit as it did before it was written as tokens.

/// Where a colour's channels come from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// 8-bit sRGB channels, as `#rrggbb`.
    Srgb8([u8; 3]),
    /// OKLCH: lightness 0–1, chroma, hue in degrees.
    Oklch([f32; 3]),
    /// Linear-light sRGB channels 0–1.
    Linear([f32; 3]),
}

/// A colour with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub source: Source,
    /// Opacity, 0–1.
    pub alpha: f32,
}

impl Default for Rgba {
    /// Fully transparent.
    fn default() -> Self {
        Rgba::TRANSPARENT
    }
}

impl Rgba {
    /// Fully transparent.
    pub const TRANSPARENT: Rgba = Rgba::linear(0.0, 0.0, 0.0, 0.0);
    /// Opaque white, in linear light.
    pub const WHITE: Rgba = Rgba::linear(1.0, 1.0, 1.0, 1.0);
    /// Opaque black, in linear light.
    pub const BLACK: Rgba = Rgba::linear(0.0, 0.0, 0.0, 1.0);

    /// Opaque 8-bit sRGB.
    pub const fn srgb_u8(r: u8, g: u8, b: u8) -> Rgba {
        Rgba {
            source: Source::Srgb8([r, g, b]),
            alpha: 1.0,
        }
    }

    /// 8-bit sRGB with 8-bit straight alpha.
    pub fn srgba_u8(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba {
            source: Source::Srgb8([r, g, b]),
            alpha: f32::from(a) / 255.0,
        }
    }

    /// Opaque packed `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Rgba {
        let [_, r, g, b] = rgb.to_be_bytes();
        Rgba::srgb_u8(r, g, b)
    }

    /// Opaque OKLCH.
    pub const fn oklch(l: f32, c: f32, h: f32) -> Rgba {
        Rgba::oklcha(l, c, h, 1.0)
    }

    /// OKLCH with alpha.
    pub const fn oklcha(l: f32, c: f32, h: f32, alpha: f32) -> Rgba {
        Rgba {
            source: Source::Oklch([l, c, h]),
            alpha,
        }
    }

    /// Linear-light sRGB with alpha.
    pub const fn linear(r: f32, g: f32, b: f32, alpha: f32) -> Rgba {
        Rgba {
            source: Source::Linear([r, g, b]),
            alpha,
        }
    }

    /// The same colour at opacity `alpha` (replacing, not multiplying, its own).
    pub const fn alpha(self, alpha: f32) -> Rgba {
        Rgba { alpha, ..self }
    }

    /// Linear-light sRGB channels, clamped to 0–1, and alpha.
    pub fn to_linear(self) -> [f32; 4] {
        let [r, g, b] = match self.source {
            Source::Srgb8(c) => c.map(|v| srgb_decode(f32::from(v) / 255.0)),
            Source::Oklch([l, c, h]) => {
                let (s, co) = h.to_radians().sin_cos();
                oklab_to_linear([l, c * co, c * s])
            }
            Source::Linear(c) => c,
        };
        [
            r.clamp(0.0, 1.0),
            g.clamp(0.0, 1.0),
            b.clamp(0.0, 1.0),
            self.alpha.clamp(0.0, 1.0),
        ]
    }

    /// This colour painted over the opaque `under`, as the app's windows blend: in
    /// sRGB-encoded space. Linear-light channels.
    pub fn over(self, under: Rgba) -> [f32; 3] {
        let [r, g, b, a] = self.to_linear();
        let [ur, ug, ub, _] = under.to_linear();
        let mix = |top: f32, bottom: f32| {
            srgb_decode(srgb_encode(top) * a + srgb_encode(bottom) * (1.0 - a))
        };
        [mix(r, ur), mix(g, ug), mix(b, ub)]
    }

    /// WCAG relative luminance of the opaque colour.
    pub fn luminance(self) -> f32 {
        let [r, g, b, _] = self.to_linear();
        luminance([r, g, b])
    }

    /// The colour in OKLab (lightness, a, b), from its clamped linear-light channels.
    pub fn to_oklab(self) -> [f32; 3] {
        match self.source {
            Source::Oklch([l, c, h]) => {
                let (s, co) = h.to_radians().sin_cos();
                [l, c * co, c * s]
            }
            _ => {
                let [r, g, b, _] = self.to_linear();
                linear_to_oklab([r, g, b])
            }
        }
    }

    /// `self` moved `t` of the way (0–1) towards `other`, in OKLab (perceptually even),
    /// opacity too. The result is written as OKLCH.
    pub fn mix(self, other: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let [l1, a1, b1] = self.to_oklab();
        let [l2, a2, b2] = other.to_oklab();
        let lerp = |x: f32, y: f32| x + (y - x) * t;
        let (l, a, b) = (lerp(l1, l2), lerp(a1, a2), lerp(b1, b2));
        let c = (a * a + b * b).sqrt();
        let h = if c < 1e-6 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        };
        Rgba::oklcha(l, c, h, lerp(self.alpha, other.alpha))
    }

    /// The colour as `#rrggbb` (or `#rrggbbaa` when translucent), for messages.
    pub fn to_hex(self) -> String {
        let [r, g, b, a] = self.to_linear();
        let byte = |v: f32| (srgb_encode(v) * 255.0).round() as u8;
        let (r, g, b) = (byte(r), byte(g), byte(b));
        if a >= 1.0 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            let a = (a * 255.0).round() as u8;
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

/// WCAG relative luminance of linear-light channels.
pub fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The WCAG 2 contrast ratio of `fg` drawn over the opaque `bg` (1 to 21). A translucent `fg`
/// is composited over `bg` first; a translucent `bg` is taken as opaque.
pub fn contrast(fg: Rgba, bg: Rgba) -> f32 {
    let solid_bg = bg.alpha(1.0);
    let fg = luminance(fg.over(solid_bg));
    let bg = solid_bg.luminance();
    let (hi, lo) = if fg > bg { (fg, bg) } else { (bg, fg) };
    (hi + 0.05) / (lo + 0.05)
}

/// IEC 61966-2-1 sRGB transfer decode.
pub fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 sRGB transfer encode.
pub fn srgb_encode(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Linear sRGB to OKLab (Björn Ottosson's matrices).
fn linear_to_oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l_, m_, s_) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

/// OKLab to linear sRGB (Björn Ottosson's matrices).
fn oklab_to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_form_it_was_written_in() {
        assert_eq!(
            Rgba::hex(0x16171c).source,
            Source::Srgb8([0x16, 0x17, 0x1c])
        );
        assert_eq!(
            Rgba::oklch(0.72, 0.16, 282.0).source,
            Source::Oklch([0.72, 0.16, 282.0])
        );
        let tint = Rgba::oklch(0.5, 0.1, 20.0).alpha(0.18);
        assert_eq!(tint.alpha, 0.18);
        assert_eq!(tint.source, Source::Oklch([0.5, 0.1, 20.0]));
        assert_eq!(
            Rgba::srgba_u8(1, 2, 3, 0x99).alpha,
            f32::from(0x99u8) / 255.0
        );
    }

    #[test]
    fn converts_to_linear_light() {
        assert_eq!(Rgba::hex(0xffffff).to_linear(), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(Rgba::hex(0x000000).to_linear(), [0.0, 0.0, 0.0, 1.0]);
        let [r, g, b, _] = Rgba::oklch(1.0, 0.0, 0.0).to_linear();
        assert!((r - 1.0).abs() < 1e-4 && (g - 1.0).abs() < 1e-4 && (b - 1.0).abs() < 1e-4);
        assert_eq!(Rgba::hex(0x336699).to_hex(), "#336699");
    }

    #[test]
    fn mixes_in_oklab() {
        let white = Rgba::hex(0xffffff);
        let black = Rgba::hex(0x000000);
        let [l, a, b] = white.to_oklab();
        assert!((l - 1.0).abs() < 1e-3 && a.abs() < 1e-3 && b.abs() < 1e-3);
        let grey = black.mix(white, 0.5);
        let Source::Oklch([l, c, _]) = grey.source else {
            panic!("written as OKLCH")
        };
        assert!((l - 0.5).abs() < 1e-3 && c < 1e-3, "{l} {c}");
        assert_eq!(black.mix(white, 0.0).to_hex(), "#000000");
        assert_eq!(black.mix(white, 1.0).to_hex(), "#ffffff");
        let half_clear = white.mix(white.alpha(0.0), 0.5);
        assert!((half_clear.alpha - 0.5).abs() < 1e-6);
        // A colour written as OKLCH mixes from its own channels.
        let accent = Rgba::oklch(0.72, 0.16, 282.0);
        assert_eq!(accent.to_oklab()[0], 0.72);
    }

    #[test]
    fn contrast_matches_wcag() {
        let black_on_white = contrast(Rgba::BLACK, Rgba::WHITE);
        assert!((black_on_white - 21.0).abs() < 0.01, "{black_on_white}");
        assert!((contrast(Rgba::WHITE, Rgba::WHITE) - 1.0).abs() < 1e-6);
        // #777 on white is the classic 4.48:1.
        let grey = contrast(Rgba::hex(0x777777), Rgba::WHITE);
        assert!((grey - 4.48).abs() < 0.01, "{grey}");
        // Translucent text is composited first, in sRGB: half-opaque black on white is #808080.
        let half = contrast(Rgba::BLACK.alpha(0.5), Rgba::WHITE);
        assert!(half > 3.0 && half < 5.0, "{half}");
    }
}
