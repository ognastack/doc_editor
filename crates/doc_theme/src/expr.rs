//! What a theme file's values say, before they are worked out: colour expressions
//! (`#rrggbb`, `oklch(…)`, a palette name, another key, `mix(…)`, `alpha(…)`), numbers and the
//! scales' step names, and the few named choices.

use crate::visit::{Kind, RADIUS_NAMES, SPACE_NAMES};
use crate::{Density, PanelStyle, Rgba};

/// A colour as written.
#[derive(Clone, Debug, PartialEq)]
pub enum ColorExpr {
    Lit(Rgba),
    /// A palette colour (`accent`, or one the file names in `[palette]`).
    Name(String),
    /// Another key's colour (`surface.base`).
    Ref(String),
    /// `mix(a, b, t)`: `t` of the way from `a` to `b`, in OKLab.
    Mix(Box<ColorExpr>, Box<ColorExpr>, f32),
    /// `alpha(c, a)`: `c` at opacity `a`.
    Alpha(Box<ColorExpr>, f32),
}

/// One shadow layer as written: `"x y blur spread colour"`, `inset` at the end for an inner
/// shadow.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowExpr {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: ColorExpr,
    pub inset: bool,
}

/// A value as written, for a key of a known [`Kind`].
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Color(ColorExpr),
    /// `None` is `"none"`.
    OptColor(Option<ColorExpr>),
    Number(f32),
    Bool(bool),
    /// `None` is `"default"`.
    Font(Option<String>),
    Density(Density),
    PanelStyle(PanelStyle),
    Pair(Option<[f32; 2]>),
    Shadows(Vec<ShadowExpr>),
    /// The same value as another key of the same kind (and for numbers, a scale step:
    /// `"md"` is `radius.md`, `"s4"` is `space.s4`).
    Ref(String),
}

/// A TOML value of a theme file, reduced to what themes use.
#[derive(Clone, Debug, PartialEq)]
pub enum Raw {
    Str(String),
    Num(f64),
    Bool(bool),
    Array(Vec<Raw>),
    /// A table or a date: never a theme value.
    Other,
}

impl Raw {
    fn describe(&self) -> &'static str {
        match self {
            Raw::Str(_) => "text",
            Raw::Num(_) => "a number",
            Raw::Bool(_) => "true or false",
            Raw::Array(_) => "a list",
            Raw::Other => "a table",
        }
    }
}

/// Whether `s` reads as another key (`surface.base`): dotted words.
fn is_key_path(s: &str) -> bool {
    s.contains('.')
        && s.split('.').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                && !seg.starts_with(|c: char| c.is_ascii_digit())
        })
}

/// Reads `raw` as a value for a key of kind `kind`.
pub fn expr_for(kind: Kind, raw: &Raw) -> Result<Expr, String> {
    let wrong = |want: &str| Err(format!("expects {want}, not {}", raw.describe()));
    match kind {
        Kind::Color => match raw {
            Raw::Str(s) => Ok(match parse_color(s)? {
                ColorExpr::Ref(k) => Expr::Ref(k),
                c => Expr::Color(c),
            }),
            _ => wrong("a colour"),
        },
        Kind::OptColor => match raw {
            Raw::Str(s) if s.trim().eq_ignore_ascii_case("none") => Ok(Expr::OptColor(None)),
            Raw::Str(s) => Ok(match parse_color(s)? {
                ColorExpr::Ref(k) => Expr::Ref(k),
                c => Expr::OptColor(Some(c)),
            }),
            _ => wrong("a colour or \"none\""),
        },
        Kind::Number => match raw {
            Raw::Num(n) if n.is_finite() => Ok(Expr::Number(*n as f32)),
            Raw::Str(s) => {
                let s = s.trim();
                if let Some(step) = RADIUS_NAMES.iter().find(|n| **n == s) {
                    Ok(Expr::Ref(format!("radius.{step}")))
                } else if let Some(step) = SPACE_NAMES.iter().find(|n| **n == s) {
                    Ok(Expr::Ref(format!("space.{step}")))
                } else if is_key_path(s) {
                    Ok(Expr::Ref(s.to_owned()))
                } else if let Ok(n) = s.parse::<f32>() {
                    Ok(Expr::Number(n))
                } else {
                    Err(format!(
                        "\"{s}\" isn't a number, a radius step (none, xs, sm, md, lg, xl, xxl, \
                         full), a spacing step (hair, s1 … s40) or another value's key"
                    ))
                }
            }
            _ => wrong("a number"),
        },
        Kind::Bool => match raw {
            Raw::Bool(b) => Ok(Expr::Bool(*b)),
            Raw::Str(s) if is_key_path(s.trim()) => Ok(Expr::Ref(s.trim().to_owned())),
            _ => wrong("true or false"),
        },
        Kind::Font => match raw {
            Raw::Str(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("default") => {
                Ok(Expr::Font(None))
            }
            Raw::Str(s) => Ok(Expr::Font(Some(s.trim().to_owned()))),
            _ => wrong("a font family's name"),
        },
        Kind::Density => match raw {
            Raw::Str(s) => match s.trim() {
                "compact" => Ok(Expr::Density(Density::Compact)),
                "regular" => Ok(Expr::Density(Density::Regular)),
                "comfortable" => Ok(Expr::Density(Density::Comfortable)),
                other => Err(format!(
                    "\"{other}\" isn't a density: use compact, regular or comfortable"
                )),
            },
            _ => wrong("compact, regular or comfortable"),
        },
        Kind::PanelStyle => match raw {
            Raw::Str(s) => match s.trim() {
                "flat" => Ok(Expr::PanelStyle(PanelStyle::Flat)),
                "card" => Ok(Expr::PanelStyle(PanelStyle::Card)),
                other => Err(format!("\"{other}\" isn't a panel style: use flat or card")),
            },
            _ => wrong("flat or card"),
        },
        Kind::Pair => match raw {
            Raw::Str(s) if s.trim().eq_ignore_ascii_case("none") => Ok(Expr::Pair(None)),
            Raw::Array(items) => match items.as_slice() {
                [Raw::Num(a), Raw::Num(b)] => Ok(Expr::Pair(Some([*a as f32, *b as f32]))),
                _ => Err("expects two numbers, [width, offset]".into()),
            },
            _ => wrong("[width, offset] or \"none\""),
        },
        Kind::Shadows => match raw {
            Raw::Array(items) => items
                .iter()
                .map(|item| match item {
                    Raw::Str(s) => parse_shadow(s),
                    other => Err(format!(
                        "a shadow is written as text (\"0 1 2 0 #0003\"), not {}",
                        other.describe()
                    )),
                })
                .collect::<Result<_, _>>()
                .map(Expr::Shadows),
            Raw::Str(s) if s.trim().eq_ignore_ascii_case("none") => Ok(Expr::Shadows(Vec::new())),
            Raw::Str(s) if is_key_path(s.trim()) => Ok(Expr::Ref(s.trim().to_owned())),
            _ => wrong("a list of shadows"),
        },
    }
}

/// One shadow layer: two to four numbers (x, y, blur, spread), a colour, and `inset` at the
/// end for an inner shadow.
pub fn parse_shadow(s: &str) -> Result<ShadowExpr, String> {
    let mut rest = s.trim();
    let mut inset = false;
    if let Some(head) = rest.strip_suffix("inset")
        && (head.is_empty() || head.ends_with(char::is_whitespace))
    {
        inset = true;
        rest = head.trim_end();
    }
    let mut nums = Vec::new();
    while nums.len() < 4 {
        let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        match word.parse::<f32>() {
            Ok(n) => {
                nums.push(n);
                rest = tail.trim_start();
            }
            Err(_) => break,
        }
    }
    if nums.len() < 2 {
        return Err(format!(
            "\"{s}\" isn't a shadow: write \"x y blur spread colour\", like \"0 1 3 0 alpha(black, 0.2)\""
        ));
    }
    if rest.is_empty() {
        return Err(format!("the shadow \"{s}\" has no colour"));
    }
    let color = parse_color(rest)?;
    let at = |i: usize| nums.get(i).copied().unwrap_or(0.0);
    Ok(ShadowExpr {
        x: at(0),
        y: at(1),
        blur: at(2),
        spread: at(3),
        color,
        inset,
    })
}

/// A colour expression: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `oklch(L C H [/ a])`,
/// `rgb(r g b [/ a])`, `linear(r g b [/ a])`, a palette name, another key, `mix(a, b, t)` or
/// `alpha(c, a)`. Lightness, `t` and opacities may be percentages.
pub fn parse_color(s: &str) -> Result<ColorExpr, String> {
    let mut p = Parser { s, i: 0 };
    let c = p.color()?;
    p.ws();
    if p.i < s.len() {
        return Err(format!(
            "unexpected \"{}\" after the colour in \"{s}\"",
            &s[p.i..]
        ));
    }
    Ok(c)
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.s[self.i..].starts_with(char::is_whitespace) {
            self.i += self.s[self.i..].chars().next().map_or(1, char::len_utf8);
        }
    }

    fn peek(&self) -> Option<char> {
        self.s[self.i..].chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        self.ws();
        if self.peek() == Some(c) {
            self.i += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char, what: &str) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("expected \"{c}\" {what} in \"{}\"", self.s))
        }
    }

    fn word(&mut self) -> &str {
        self.ws();
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' {
                self.i += 1;
            } else {
                break;
            }
        }
        &self.s[start..self.i]
    }

    /// A number, as a fraction when written as a percentage of `pct_of`.
    fn number(&mut self, pct_of: f32) -> Result<f32, String> {
        self.ws();
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E') {
                self.i += 1;
            } else {
                break;
            }
        }
        let text = &self.s[start..self.i];
        let n: f32 = text
            .parse()
            .map_err(|_| format!("expected a number in \"{}\"", self.s))?;
        if self.peek() == Some('%') {
            self.i += 1;
            return Ok(n / 100.0 * pct_of);
        }
        Ok(n)
    }

    /// Three channels, then `/ alpha` or a fourth number for alpha.
    fn channels(&mut self, pct: [f32; 3]) -> Result<([f32; 3], f32), String> {
        let mut c = [0.0; 3];
        for (i, v) in c.iter_mut().enumerate() {
            if i > 0 {
                self.eat(',');
            }
            *v = self.number(pct[i])?;
        }
        let alpha = if self.eat('/') || self.eat(',') {
            self.number(1.0)?
        } else {
            1.0
        };
        self.expect(')', "to close the colour")?;
        Ok((c, alpha))
    }

    fn color(&mut self) -> Result<ColorExpr, String> {
        self.ws();
        if self.peek() == Some('#') {
            self.i += 1;
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.i += 1;
            }
            return hex(&self.s[start..self.i]).map(ColorExpr::Lit);
        }
        let word = self.word().to_owned();
        if word.is_empty() {
            return Err(format!("expected a colour in \"{}\"", self.s));
        }
        self.ws();
        if self.peek() != Some('(') {
            return Ok(if word.contains('.') {
                ColorExpr::Ref(word)
            } else {
                ColorExpr::Name(word)
            });
        }
        self.i += 1;
        match word.as_str() {
            "oklch" => {
                let ([l, c, h], a) = self.channels([1.0, 0.4, 360.0])?;
                Ok(ColorExpr::Lit(Rgba::oklcha(l, c, h, a)))
            }
            "linear" => {
                let ([r, g, b], a) = self.channels([1.0, 1.0, 1.0])?;
                Ok(ColorExpr::Lit(Rgba::linear(r, g, b, a)))
            }
            "rgb" | "rgba" => {
                let (c, a) = self.channels([255.0, 255.0, 255.0])?;
                let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
                Ok(ColorExpr::Lit(
                    Rgba::srgb_u8(byte(c[0]), byte(c[1]), byte(c[2])).alpha(a),
                ))
            }
            "mix" => {
                let a = self.color()?;
                self.expect(',', "between mix's colours")?;
                let b = self.color()?;
                self.expect(',', "before mix's amount")?;
                let t = self.number(1.0)?;
                self.expect(')', "to close mix(…)")?;
                Ok(ColorExpr::Mix(Box::new(a), Box::new(b), t))
            }
            "alpha" => {
                let c = self.color()?;
                self.expect(',', "before the opacity")?;
                let a = self.number(1.0)?;
                self.expect(')', "to close alpha(…)")?;
                Ok(ColorExpr::Alpha(Box::new(c), a))
            }
            other => Err(format!(
                "\"{other}(…)\" isn't a colour function: use oklch, rgb, linear, mix or alpha"
            )),
        }
    }
}

/// `rgb`, `rgba`, `rrggbb` or `rrggbbaa`.
fn hex(digits: &str) -> Result<Rgba, String> {
    let nib = |i: usize| u8::from_str_radix(&digits[i..=i], 16).unwrap_or(0);
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).unwrap_or(0);
    match digits.len() {
        3 | 4 => {
            let [r, g, b] = [0, 1, 2].map(|i| nib(i) * 17);
            Ok(if digits.len() == 4 {
                Rgba::srgba_u8(r, g, b, nib(3) * 17)
            } else {
                Rgba::srgb_u8(r, g, b)
            })
        }
        6 => Ok(Rgba::srgb_u8(byte(0), byte(2), byte(4))),
        8 => Ok(Rgba::srgba_u8(byte(0), byte(2), byte(4), byte(6))),
        _ => Err(format!(
            "\"#{digits}\" isn't a colour: use #rgb, #rrggbb or #rrggbbaa"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(s: &str) -> Rgba {
        match parse_color(s).unwrap() {
            ColorExpr::Lit(c) => c,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_hex_in_every_length() {
        assert_eq!(lit("#abc"), Rgba::srgb_u8(0xaa, 0xbb, 0xcc));
        assert_eq!(lit("#f3f4f7"), Rgba::srgb_u8(0xf3, 0xf4, 0xf7));
        assert_eq!(lit("#11223380"), Rgba::srgba_u8(0x11, 0x22, 0x33, 0x80));
        assert_eq!(lit("#0008"), Rgba::srgba_u8(0, 0, 0, 0x88));
        assert!(parse_color("#12345").is_err());
    }

    #[test]
    fn reads_oklch_rgb_and_linear() {
        assert_eq!(lit("oklch(0.72 0.16 282)"), Rgba::oklch(0.72, 0.16, 282.0));
        assert_eq!(
            lit("oklch(72% 0.16 282 / 0.5)"),
            Rgba::oklcha(0.72, 0.16, 282.0, 0.5)
        );
        assert_eq!(
            lit("oklch(0.5, 0.1, 20, 0.25)"),
            Rgba::oklcha(0.5, 0.1, 20.0, 0.25)
        );
        assert_eq!(lit("rgb(255 0 128)"), Rgba::srgb_u8(255, 0, 128));
        assert_eq!(lit("linear(1 1 1 / 0)"), Rgba::linear(1.0, 1.0, 1.0, 0.0));
        assert!(parse_color("hsl(1 2 3)").is_err());
        assert!(parse_color("oklch(0.5 0.1)").is_err());
    }

    #[test]
    fn reads_names_references_and_functions() {
        assert_eq!(parse_color("accent"), Ok(ColorExpr::Name("accent".into())));
        assert_eq!(
            parse_color("surface.base"),
            Ok(ColorExpr::Ref("surface.base".into()))
        );
        assert_eq!(
            parse_color("alpha(accent, 18%)"),
            Ok(ColorExpr::Alpha(
                Box::new(ColorExpr::Name("accent".into())),
                0.18
            ))
        );
        assert_eq!(
            parse_color("mix(#000, text.base, 0.25)"),
            Ok(ColorExpr::Mix(
                Box::new(ColorExpr::Lit(Rgba::srgb_u8(0, 0, 0))),
                Box::new(ColorExpr::Ref("text.base".into())),
                0.25
            ))
        );
        assert!(parse_color("alpha(accent)").is_err());
        assert!(parse_color("accent extra").is_err());
    }

    #[test]
    fn reads_numbers_and_steps() {
        assert_eq!(
            expr_for(Kind::Number, &Raw::Num(4.0)),
            Ok(Expr::Number(4.0))
        );
        assert_eq!(
            expr_for(Kind::Number, &Raw::Str("md".into())),
            Ok(Expr::Ref("radius.md".into()))
        );
        assert_eq!(
            expr_for(Kind::Number, &Raw::Str("s4".into())),
            Ok(Expr::Ref("space.s4".into()))
        );
        assert_eq!(
            expr_for(Kind::Number, &Raw::Str("chip.radius".into())),
            Ok(Expr::Ref("chip.radius".into()))
        );
        assert!(expr_for(Kind::Number, &Raw::Str("huge".into())).is_err());
        assert!(expr_for(Kind::Number, &Raw::Bool(true)).is_err());
    }

    #[test]
    fn reads_choices() {
        assert_eq!(
            expr_for(Kind::Density, &Raw::Str("compact".into())),
            Ok(Expr::Density(Density::Compact))
        );
        assert_eq!(
            expr_for(Kind::PanelStyle, &Raw::Str("card".into())),
            Ok(Expr::PanelStyle(PanelStyle::Card))
        );
        assert!(expr_for(Kind::PanelStyle, &Raw::Str("glass".into())).is_err());
        assert_eq!(
            expr_for(Kind::Font, &Raw::Str("default".into())),
            Ok(Expr::Font(None))
        );
        assert_eq!(
            expr_for(Kind::OptColor, &Raw::Str("none".into())),
            Ok(Expr::OptColor(None))
        );
        assert_eq!(
            expr_for(Kind::Pair, &Raw::Array(vec![Raw::Num(2.0), Raw::Num(-1.0)])),
            Ok(Expr::Pair(Some([2.0, -1.0])))
        );
    }

    #[test]
    fn reads_shadows() {
        let s = parse_shadow("0 1 2 0 alpha(shadow, 0.5)").unwrap();
        assert_eq!(
            (s.x, s.y, s.blur, s.spread, s.inset),
            (0.0, 1.0, 2.0, 0.0, false)
        );
        let s = parse_shadow("0 0 0 0.5 card_border inset").unwrap();
        assert!(s.inset);
        assert_eq!(s.color, ColorExpr::Name("card_border".into()));
        assert!(parse_shadow("0 #000").is_err());
        assert!(parse_shadow("0 1 2 0").is_err());
    }
}
