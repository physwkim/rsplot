//! Small helpers for the egui [`Color32`] type, shared by the widget and render
//! layers.

use egui::Color32;

/// An invalid colour passed to [`rgba_from_name`], [`rgba_from_u8`] or
/// [`rgba_from_f64`] (silx `colors.rgba` raises `ValueError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorError {
    /// The string is not a name, `C<n>` index or `#RRGGBB[AA]` code.
    InvalidString(String),
    /// A sequence with other than 3 or 4 components.
    BadComponentCount(usize),
}

impl std::fmt::Display for ColorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidString(s) => write!(f, "The string '{s}' is not a valid color"),
            Self::BadComponentCount(n) => {
                write!(f, "The array color must have 3 or 4 compound. Found '{n}'")
            }
        }
    }
}

impl std::error::Error for ColorError {}

/// silx `colors._COLORDICT`.
const COLORDICT: [(&str, &str); 30] = [
    ("b", "#0000ff"),
    ("blue", "#0000ff"),
    ("r", "#ff0000"),
    ("red", "#ff0000"),
    ("g", "#00ff00"),
    ("green", "#00ff00"),
    ("k", "#000000"),
    ("black", "#000000"),
    ("w", "#ffffff"),
    ("white", "#ffffff"),
    ("pink", "#ff66ff"),
    ("brown", "#a52a2a"),
    ("orange", "#ff9900"),
    ("violet", "#6600ff"),
    ("gray", "#a0a0a4"),
    ("grey", "#a0a0a4"),
    ("y", "#ffff00"),
    ("yellow", "#ffff00"),
    ("m", "#ff00ff"),
    ("magenta", "#ff00ff"),
    ("c", "#00ffff"),
    ("cyan", "#00ffff"),
    ("transparent", "#00000000"),
    ("darkBlue", "#000080"),
    ("darkRed", "#800000"),
    ("darkGreen", "#008000"),
    ("darkBrown", "#660000"),
    ("darkCyan", "#008080"),
    ("darkYellow", "#808000"),
    ("darkMagenta", "#800080"),
];

/// silx `config.DEFAULT_PLOT_CURVE_COLORS`, the palette behind `C<n>` names.
const CURVE_COLORS: [&str; 10] = [
    "#1f77b4", "#ff7f0e", "#2ca02c", "#d62728", "#9467bd", "#8c564b", "#e377c2", "#7f7f7f",
    "#bcbd22", "#17becf",
];

/// silx `colors.rgba` for a string: a `_COLORDICT` name, an indexed name
/// `C<n>` (`n` taken modulo the 10 default curve colours), or a
/// `#RRGGBB` / `#RRGGBBAA` code. Components are floats in `[0, 1]`.
pub fn rgba_from_name(color: &str) -> Result<[f64; 4], ColorError> {
    let bad = || ColorError::InvalidString(color.to_string());
    if let Some((_, code)) = COLORDICT.iter().find(|(n, _)| *n == color) {
        return rgba_from_name(code);
    }
    if let Some(digits) = color.strip_prefix('C')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        // Python ints are unbounded: reduce digit by digit instead of parsing.
        let index = digits.bytes().fold(0usize, |acc, b| {
            (acc * 10 + usize::from(b - b'0')) % CURVE_COLORS.len()
        });
        return rgba_from_name(CURVE_COLORS[index]);
    }
    if (color.len() == 7 || color.len() == 9) && color.starts_with('#') {
        let hex = |i: usize| {
            color
                .get(i..i + 2)
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .map(|v| f64::from(v) / 255.0)
                .ok_or_else(bad)
        };
        let a = if color.len() == 9 { hex(7)? } else { 1.0 };
        return Ok([hex(1)?, hex(3)?, hex(5)?, a]);
    }
    Err(bad())
}

/// silx `colors.rgba` for an integer sequence: 3 or 4 components in
/// `[0, 255]`, scaled to `[0, 1]`.
pub fn rgba_from_u8(color: &[u8]) -> Result<[f64; 4], ColorError> {
    let f: Vec<f64> = color.iter().map(|&v| f64::from(v) / 255.0).collect();
    rgba_from_components(&f)
}

/// silx `colors.rgba` for a float sequence: 3 or 4 components, clipped to
/// `[0, 1]`.
pub fn rgba_from_f64(color: &[f64]) -> Result<[f64; 4], ColorError> {
    rgba_from_components(color)
}

fn rgba_from_components(c: &[f64]) -> Result<[f64; 4], ColorError> {
    let c: Vec<f64> = c.iter().map(|v| v.clamp(0.0, 1.0)).collect();
    match c[..] {
        [r, g, b] => Ok([r, g, b, 1.0]),
        [r, g, b, a] => Ok([r, g, b, a]),
        _ => Err(ColorError::BadComponentCount(c.len())),
    }
}

/// Is `color` dark: its luma below half.
pub(crate) fn is_dark(color: Color32) -> bool {
    let [r, g, b, _] = color.to_array();
    299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) < 128 * 1000
}

/// The colour of an overlay item (a marker, shape or line, the crosshair, the
/// box-zoom band, a draw-mode outline): one its owner chose, or unset. Unset
/// draws in the plot's [data foreground](crate::core::plot::Plot::data_foreground).
/// [`Self::resolve`] is the one way to the colour drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ItemColor(Option<Color32>);

impl ItemColor {
    /// No colour chosen: the plot's data foreground.
    pub const UNSET: Self = Self(None);

    /// The colour the owner chose, `None` while unset.
    pub const fn chosen(self) -> Option<Color32> {
        self.0
    }

    /// The colour drawn on a plot whose data foreground is `data_foreground`.
    pub fn resolve(self, data_foreground: Color32) -> Color32 {
        self.0.unwrap_or(data_foreground)
    }
}

impl From<Color32> for ItemColor {
    fn from(color: Color32) -> Self {
        Self(Some(color))
    }
}

/// silx `colors.greyed`: the grey `0.21·r + 0.72·g + 0.07·b` with the alpha kept.
pub fn greyed(color: [f64; 4]) -> [f64; 4] {
    let g = 0.21 * color[0] + 0.72 * color[1] + 0.07 * color[2];
    [g, g, g, color[3]]
}

/// Replace `color`'s alpha with `a`, preserving its *straight* (un-premultiplied)
/// RGB.
///
/// [`Color32`] stores premultiplied RGBA: its `r()`/`g()`/`b()` accessors return
/// channels already multiplied by alpha. Reading those and rebuilding through
/// [`Color32::from_rgba_unmultiplied`] (which premultiplies again) would
/// *double-premultiply* the RGB whenever the source alpha is below 255 — the RGB
/// is darkened toward black. Reading the straight RGB via
/// [`Color32::to_srgba_unmultiplied`] keeps the rebuild exact (silx works on
/// straight RGBA throughout; cf. `compose_per_point_alpha` in the high-level
/// widget). For a fully opaque source the result is identical to a premultiplied
/// read, so existing opaque-color call sites are unchanged.
pub(crate) fn with_alpha(color: Color32, a: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Scale `color`'s straight alpha by `factor` (clamped to `[0, 1]`), preserving
/// its straight RGB.
///
/// Equivalent to [`with_alpha`] with `round(alpha · factor)`. The alpha channel
/// is unaffected by premultiplication, so scaling it directly is correct; the
/// RGB is taken straight to avoid the double-premultiply described on
/// [`with_alpha`].
pub(crate) fn scale_alpha(color: Color32, factor: f32) -> Color32 {
    let factor = factor.clamp(0.0, 1.0);
    let a = ((color.a() as f32) * factor).round() as u8;
    with_alpha(color, a)
}

#[cfg(test)]
mod tests {
    fn close(a: [f64; 4], b: [f64; 4]) {
        for k in 0..4 {
            assert!((a[k] - b[k]).abs() < 1e-12, "{a:?} vs {b:?}");
        }
    }

    /// silx `int(match["index"]) % len(colors)` has no integer limit.
    #[test]
    fn indexed_color_name_accepts_arbitrarily_long_indices() {
        // 10**30 + 3 -> index 3
        close(
            rgba_from_name("C1000000000000000000000000000003").unwrap(),
            rgba_from_name("C3").unwrap(),
        );
    }

    /// Reference values from silx `colors.rgba` / `colors.greyed`.
    #[test]
    fn rgba_and_greyed_follow_silx() {
        close(rgba_from_name("red").unwrap(), [1.0, 0.0, 0.0, 1.0]);
        close(
            rgba_from_name("C0").unwrap(),
            [
                0.12156862745098039,
                0.4666666666666667,
                0.7058823529411765,
                1.0,
            ],
        );
        close(
            rgba_from_name("C13").unwrap(),
            [
                0.8392156862745098,
                0.15294117647058825,
                0.1568627450980392,
                1.0,
            ],
        );
        close(
            rgba_from_name("#ff800080").unwrap(),
            [1.0, 0.5019607843137255, 0.0, 0.5019607843137255],
        );
        close(rgba_from_name("transparent").unwrap(), [0.0; 4]);
        close(
            rgba_from_name("grey").unwrap(),
            [
                0.6274509803921569,
                0.6274509803921569,
                0.6431372549019608,
                1.0,
            ],
        );
        close(
            rgba_from_name("darkBlue").unwrap(),
            [0.0, 0.0, 0.5019607843137255, 1.0],
        );
        close(
            rgba_from_u8(&[255, 128, 0]).unwrap(),
            [1.0, 0.5019607843137255, 0.0, 1.0],
        );
        close(
            rgba_from_f64(&[1.5, -1.0, 0.5]).unwrap(),
            [1.0, 0.0, 0.5, 1.0],
        );
        close(
            greyed(rgba_from_name("#ff8000").unwrap()),
            [
                0.5714117647058823,
                0.5714117647058823,
                0.5714117647058823,
                1.0,
            ],
        );
        close(greyed([0.2, 0.4, 0.6, 0.5]), [0.372, 0.372, 0.372, 0.5]);
        for bad in ["#12", "nope", "c1", "#gg0000", "C"] {
            assert!(rgba_from_name(bad).is_err(), "{bad}");
        }
        assert_eq!(rgba_from_u8(&[1, 2]), Err(ColorError::BadComponentCount(2)));
    }

    use super::*;

    #[test]
    fn with_alpha_uses_straight_rgb_for_opaque_source() {
        // Opaque source: straight RGB == premultiplied RGB (lossless), so the
        // result equals a straight-RGB rebuild at the new alpha exactly.
        let src = Color32::from_rgb(200, 100, 50);
        assert_eq!(
            with_alpha(src, 28),
            Color32::from_rgba_unmultiplied(200, 100, 50, 28)
        );
        assert_eq!(with_alpha(src, 28).a(), 28);
    }

    #[test]
    fn with_alpha_does_not_double_premultiply_translucent_source() {
        // Translucent source: the old premultiplied-accessor read
        // (`from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)`) darkens the RGB
        // toward black; `with_alpha` keeps the straight RGB, so the two differ
        // and `with_alpha` is no darker on any channel. (Premultiplied storage
        // is lossy, so this asserts the *direction* rather than exact straight
        // RGB.)
        let src = Color32::from_rgba_unmultiplied(200, 100, 50, 100);
        let buggy = Color32::from_rgba_unmultiplied(src.r(), src.g(), src.b(), 40);
        let fixed = with_alpha(src, 40);
        assert_ne!(
            fixed, buggy,
            "with_alpha must not reproduce the double-premultiply"
        );
        assert!(
            fixed.r() >= buggy.r() && fixed.g() >= buggy.g() && fixed.b() >= buggy.b(),
            "fixed {fixed:?} must be no darker than buggy {buggy:?}"
        );
        assert!(
            fixed.r() > buggy.r() || fixed.g() > buggy.g() || fixed.b() > buggy.b(),
            "the bug actually darkened at least one channel"
        );
        assert_eq!(fixed.a(), 40);
    }

    #[test]
    fn scale_alpha_scales_alpha_and_clamps() {
        // Opaque source so the straight RGB is lossless; only the alpha math is
        // under test.
        let src = Color32::from_rgb(10, 20, 30);
        // factor 0.5 -> alpha round(255·0.5) = 128, RGB preserved.
        assert_eq!(
            scale_alpha(src, 0.5),
            Color32::from_rgba_unmultiplied(10, 20, 30, 128)
        );
        // factor > 1 saturates at the source alpha; a negative factor clamps to 0.
        assert_eq!(scale_alpha(src, 2.0).a(), 255);
        assert_eq!(scale_alpha(src, -1.0).a(), 0);
    }
}
