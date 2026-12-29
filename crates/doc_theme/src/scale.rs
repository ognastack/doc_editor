//! Shape, spacing, type and motion scales.

use crate::group;

/// A step of the corner radius scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum R {
    None,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
    /// Round ends (pills, dots).
    Full,
}

/// Corner radii, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RadiusScale {
    pub none: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
    /// Large enough to round any control's ends.
    pub full: f32,
}

impl RadiusScale {
    /// The radius of step `r`.
    pub fn get(&self, r: R) -> f32 {
        match r {
            R::None => self.none,
            R::Xs => self.xs,
            R::Sm => self.sm,
            R::Md => self.md,
            R::Lg => self.lg,
            R::Xl => self.xl,
            R::Xxl => self.xxl,
            R::Full => self.full,
        }
    }
}

/// A step of the spacing scale. In Classic step `Sn` is `n` × 2 points (`S4` is 8), and
/// `Hair` is 1; [`Density`] scales them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Space {
    Hair,
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
    S7,
    S8,
    S10,
    S12,
    S14,
    S16,
    S20,
    S40,
}

impl Space {
    /// Every step, smallest first.
    pub const ALL: [Space; 15] = [
        Space::Hair,
        Space::S1,
        Space::S2,
        Space::S3,
        Space::S4,
        Space::S5,
        Space::S6,
        Space::S7,
        Space::S8,
        Space::S10,
        Space::S12,
        Space::S14,
        Space::S16,
        Space::S20,
        Space::S40,
    ];

    fn index(self) -> usize {
        Space::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// Spacing between and inside elements, in points, before [`Density`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpaceScale {
    /// One value per [`Space::ALL`] step.
    pub steps: [f32; 15],
}

impl SpaceScale {
    /// Classic's scale: 1, then 2 points a step.
    pub const CLASSIC: SpaceScale = SpaceScale {
        steps: [
            1.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 40.0, 80.0,
        ],
    };

    /// The scale at density `k`; `Hair` stays a hairline.
    pub fn densified(&self, k: f32) -> SpaceScale {
        use crate::Dense;
        let mut steps = self.steps.dense(k);
        steps[0] = self.steps[0];
        SpaceScale { steps }
    }

    /// The spacing of step `s`.
    pub fn get(&self, s: Space) -> f32 {
        self.steps[s.index()]
    }
}

/// How tightly the UI is packed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Density {
    Compact,
    #[default]
    Regular,
    Comfortable,
}

impl Density {
    /// What spacing and padding are multiplied by. Regular is exactly 1, so values are kept
    /// as written.
    pub fn factor(self) -> f32 {
        match self {
            Density::Compact => 0.8,
            Density::Regular => 1.0,
            Density::Comfortable => 1.2,
        }
    }
}

/// A step of the icon size scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconSize {
    /// Status chips and badges.
    Xs,
    /// Small buttons, row adornments.
    Sm,
    /// List rows and toolbars.
    Md,
    /// Headers.
    Lg,
    /// Empty states.
    Xl,
}

/// Icon sizes, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IconScale {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

impl IconScale {
    /// The size of step `s`.
    pub fn get(&self, s: IconSize) -> f32 {
        match s {
            IconSize::Xs => self.xs,
            IconSize::Sm => self.sm,
            IconSize::Md => self.md,
            IconSize::Lg => self.lg,
            IconSize::Xl => self.xl,
        }
    }
}

group! {
    /// One box-shadow layer, in points.
    pub struct Shadow {
        value x: f32,
        value y: f32,
        /// Blur radius (twice the Gaussian's deviation, as CSS).
        value blur: f32,
        value spread: f32,
        color color,
        value inset: bool,
    }
}

impl<C: Copy> Shadow<C> {
    /// A drop shadow `y` points down.
    pub fn drop(y: f32, blur: f32, color: C) -> Self {
        Shadow {
            x: 0.0,
            y,
            blur,
            spread: 0.0,
            color,
            inset: false,
        }
    }

    /// A hairline ring around the shape.
    pub fn ring(color: C) -> Self {
        Shadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            spread: 0.5,
            color,
            inset: false,
        }
    }
}

/// The most layers a gradient value lists.
pub const MAX_GRADIENT_LAYERS: usize = 8;

/// The most colour stops one gradient layer has (the toolkit draws at most this many).
pub const MAX_GRADIENT_STOPS: usize = 16;

/// Where a gradient layer's colours run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientShape {
    /// Along a line at `angle` degrees, as CSS writes it: 0 runs to the top, 90 to the right,
    /// 180 down.
    Linear { angle: f32 },
    /// Out from `center` (fractions of the box: `[0.5, 0.5]` is its middle) to an ellipse
    /// whose radii are fractions of the box's width and height.
    Radial { center: [f32; 2], radius: [f32; 2] },
}

impl Default for GradientShape {
    /// Top to bottom.
    fn default() -> Self {
        GradientShape::Linear { angle: 180.0 }
    }
}

/// One gradient layer: a shape and its colour stops, each at a position from 0 (the start
/// of the line, or the centre) to 1 (its end, or the ellipse's edge), in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gradient<C = crate::Rgba> {
    pub shape: GradientShape,
    pub stops: Vec<(f32, C)>,
}

impl<C: Copy> Gradient<C> {
    /// The same gradient with every colour passed through `f`.
    pub fn map_colors<D: Copy>(&self, f: &mut impl FnMut(C) -> D) -> Gradient<D> {
        Gradient {
            shape: self.shape,
            stops: self.stops.iter().map(|&(t, c)| (t, f(c))).collect(),
        }
    }
}

/// Shadows as data: lists of layers painted in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elevation<C = crate::Rgba> {
    /// Cards and raised controls.
    pub raised: Vec<Shadow<C>>,
    /// Popovers and menus.
    pub floating: Vec<Shadow<C>>,
    /// Dialogs and sheets.
    pub overlay: Vec<Shadow<C>>,
    /// Neutral buttons.
    pub button: Vec<Shadow<C>>,
    /// Contrast (filled) buttons.
    pub button_contrast: Vec<Shadow<C>>,
    /// Small elements (badges, knobs' edge).
    pub elements: Vec<Shadow<C>>,
    /// The older popover and hover-card shadow.
    pub md: Vec<Shadow<C>>,
    /// Switch knobs.
    pub knob: Vec<Shadow<C>>,
}

impl<C: Copy> Elevation<C> {
    /// The same shadows with every colour passed through `f`.
    pub fn map_colors<D: Copy>(&self, f: &mut impl FnMut(C) -> D) -> Elevation<D> {
        let mut list = |l: &Vec<Shadow<C>>| l.iter().map(|s| s.map_colors(&mut *f)).collect();
        Elevation {
            raised: list(&self.raised),
            floating: list(&self.floating),
            overlay: list(&self.overlay),
            button: list(&self.button),
            button_contrast: list(&self.button_contrast),
            elements: list(&self.elements),
            md: list(&self.md),
            knob: list(&self.knob),
        }
    }
}

/// One text style: size, weight and line height in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: f32,
    pub line_height: f32,
    /// Set in the monospace family.
    pub mono: bool,
}

impl TextStyle {
    /// A proportional style.
    pub const fn new(size: f32, weight: f32, line_height: f32) -> TextStyle {
        TextStyle {
            size,
            weight,
            line_height,
            mono: false,
        }
    }
}

/// Font families by name. `None` keeps the platform's default for that role.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fonts {
    /// Controls and labels.
    pub ui: Option<String>,
    /// Code, the terminal and ids.
    pub mono: Option<String>,
    /// Rendered notes.
    pub prose: Option<String>,
}

/// The type scale (data only; the UI layer turns it into its text styles).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typography {
    pub fonts: Fonts,
    /// Controls and body copy.
    pub ui: TextStyle,
    pub ui_medium: TextStyle,
    /// `ui` on a tighter line (inputs, menu items).
    pub ui_compact: TextStyle,
    /// Captions.
    pub small: TextStyle,
    pub small_medium: TextStyle,
    pub body: TextStyle,
    pub body_medium: TextStyle,
    pub text_small: TextStyle,
    pub text_small_medium: TextStyle,
    pub text_xsmall: TextStyle,
    pub text_xsmall_medium: TextStyle,
    pub mono: TextStyle,
    /// The note editor's text (monospaced in Classic).
    pub editor: TextStyle,
    /// The UI's overall zoom (1 is as designed).
    pub ui_scale: f32,
}

/// A spring: perceptual duration in seconds and bounce (−1 to 1, 0 critically damped).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub duration: f32,
    pub bounce: f32,
}

/// How things move.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    /// Controls changing state (switches, checkboxes, colours).
    pub control: Spring,
    /// Overlays opening and closing.
    pub overlay: Spring,
    /// Panes and sections opening and closing.
    pub disclosure: Spring,
    /// Leave out movement wherever it isn't needed to follow what happened.
    pub reduced: bool,
}
