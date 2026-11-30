//! The data↔screen coordinate transform — the single source of truth.
//!
//! Both consumers derive their mapping from one [`Transform`] built from the
//! same (limits, area): the wgpu shader gets an orthographic transformed→NDC
//! matrix ([`Transform::ortho_matrix`]), and the egui chrome gets
//! [`Transform::data_to_pixel`] / [`Transform::pixel_to_data`] (`doc/design.md`
//! §4). Computing the mapping in two places is what makes the image and the
//! axes drift apart by a pixel, so it lives here once.
//!
//! Each axis is an [`Axis`] with a [`Scale`] (linear or log10) and an
//! `inverted` flag. Everything funnels through one normalized coordinate
//! `t ∈ [0, 1]` ([`Axis::norm`] / [`Axis::denorm`]), so linear, inverted, and
//! log axes share a single code path (`doc/design.md` §13 Wave A).
//!
//! Scope note: [`Transform::ortho_matrix`] is affine, so it expresses linear and
//! inverted axes exactly. For a log axis the GPU producers upload `log10`-mapped
//! coordinates and the matrix maps the log-space limits linearly; the pixel
//! mapping ([`Axis::norm`]) is exact for all scales (`doc/design.md` §12·§13 A3).

use egui::{Pos2, Rect, emath::RectTransform, pos2};

/// Per-axis scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// `t = (v - min) / (max - min)`.
    Linear,
    /// `t = (log10 v - log10 min) / (log10 max - log10 min)`; requires `min > 0`.
    Log10,
    /// `t = (asinh v - asinh min) / (asinh max - asinh min)` (silx `"asinh"`);
    /// defined for every finite value, linear near 0 and logarithmic far out.
    Asinh,
}

impl Scale {
    /// Map a data value into the scale's transformed space (silx
    /// `axis_scale.apply`). A non-positive value on a log axis is NaN.
    pub fn apply(self, v: f64) -> f64 {
        match self {
            Scale::Linear => v,
            Scale::Log10 => {
                if v > 0.0 {
                    v.log10()
                } else {
                    f64::NAN
                }
            }
            Scale::Asinh => v.asinh(),
        }
    }

    /// Inverse of [`Scale::apply`] (silx `axis_scale.revert`).
    pub fn revert(self, v: f64) -> f64 {
        match self {
            Scale::Linear => v,
            Scale::Log10 => 10f64.powf(v),
            Scale::Asinh => v.sinh(),
        }
    }

    /// The float32-safe window of this scale (silx `axis_scale.safeRange`):
    /// log keeps the lower bound strictly positive, linear and asinh do not.
    pub fn safe_range(self) -> (f64, f64) {
        match self {
            Scale::Log10 => (FLOAT32_MINPOS, FLOAT32_SAFE_MAX),
            Scale::Linear | Scale::Asinh => (FLOAT32_SAFE_MIN, FLOAT32_SAFE_MAX),
        }
    }

    /// Whether `v` lies in [`Self::safe_range`] (silx `inSafeRange`; NaN is not).
    pub fn in_safe_range(self, v: f64) -> bool {
        let (lo, hi) = self.safe_range();
        (lo..=hi).contains(&v)
    }

    /// `v` clipped into [`Self::safe_range`] (silx `clipToSafeRange`).
    pub fn clip_to_safe(self, v: f64) -> f64 {
        let (lo, hi) = self.safe_range();
        v.clamp(lo, hi)
    }

    /// The code the shaders read for this scale (`axis_scale.wgsl`, silx
    /// `GLPlotImage._SHADER_AXIS_SCALES`): 0 linear, 1 log10, 2 asinh.
    pub fn shader_code(self) -> u32 {
        match self {
            Scale::Linear => 0,
            Scale::Log10 => 1,
            Scale::Asinh => 2,
        }
    }

    /// Whether `v` can be placed on this scale (silx `axis_scale.isValid`).
    pub fn is_valid(self, v: f64) -> bool {
        v.is_finite()
            && match self {
                Scale::Linear | Scale::Asinh => true,
                Scale::Log10 => v > 0.0,
            }
    }
}

/// Which Y axis a curve is plotted against (silx `YAxis`): the main left axis,
/// the secondary right axis, or one of the additional stacked axes
/// (`doc/design.md` §13 A5 + multi-axis extension).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum YAxis {
    /// The main left Y axis (`Plot::limits`).
    #[default]
    Left,
    /// The secondary right Y axis (`Plot::y2`).
    Right,
    /// One of the additional Y axes beyond the built-in left/right pair, indexed
    /// into `Plot::extra`. Each carries its own range, scale, side, and label;
    /// curves bound here plot against `Plot::extra[index]` and its ticks/label
    /// are drawn stacked outward in the configured [`AxisSide`] gutter. A curve
    /// bound to an unknown index (or an axis with no range yet) falls back to the
    /// left transform.
    Extra(usize),
}

/// Which gutter a Y axis' ticks and label are drawn in. The built-in axes are
/// fixed (`Left` for [`YAxis::Left`], the right gutter for [`YAxis::Right`]);
/// each [`YAxis::Extra`] axis chooses its side, and same-side extra axes stack
/// outward in creation order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AxisSide {
    /// Ticks and label in the left gutter.
    Left,
    /// Ticks and label in the right gutter (the default secondary placement).
    #[default]
    Right,
}

/// One axis: a data range, a scale, and a direction flag.
///
/// Preconditions: `max > min`; for [`Scale::Log10`], also `min > 0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    pub min: f64,
    pub max: f64,
    pub scale: Scale,
    /// When true, the normalized coordinate is flipped (`t → 1 - t`), reversing
    /// the on-screen direction of the axis.
    pub inverted: bool,
}

impl Axis {
    /// An axis showing a stored range. A bound without a logarithm on a log
    /// axis reads as 10^0 (GLPlotFrame.py:668-669).
    pub fn displayed(min: f64, max: f64, scale: Scale, inverted: bool) -> Axis {
        let bound = |v: f64| if scale.is_valid(v) { v } else { 1.0 };
        Axis {
            min: bound(min),
            max: bound(max),
            scale,
            inverted,
        }
    }

    /// A linear, non-inverted axis over `[min, max]`.
    pub fn linear(min: f64, max: f64) -> Self {
        Self {
            min,
            max,
            scale: Scale::Linear,
            inverted: false,
        }
    }

    /// Map a data value to its normalized coordinate `t ∈ [0, 1]` (0 at the low
    /// screen edge, 1 at the high edge), applying scale and inversion.
    pub fn norm(&self, v: f64) -> f64 {
        let (lo, hi) = (self.scale.apply(self.min), self.scale.apply(self.max));
        let t = (self.scale.apply(v) - lo) / (hi - lo);
        if self.inverted { 1.0 - t } else { t }
    }

    /// Inverse of [`Axis::norm`]: map a normalized coordinate back to data.
    pub fn denorm(&self, t: f64) -> f64 {
        let t = if self.inverted { 1.0 - t } else { t };
        let (lo, hi) = (self.scale.apply(self.min), self.scale.apply(self.max));
        self.scale.revert(lo + t * (hi - lo))
    }

    /// The axis range in transformed (post-scale) space, as `(value at t = 0,
    /// value at t = 1)`. Inversion swaps the endpoints. This is the affine
    /// coordinate the orthographic matrix maps to NDC.
    fn effective_range(&self) -> (f64, f64) {
        let (lo, hi) = (self.scale.apply(self.min), self.scale.apply(self.max));
        if self.inverted { (hi, lo) } else { (lo, hi) }
    }
}

/// The dimension a keep-aspect fit leaves alone (silx `findDimToKeep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepDim {
    X,
    Y,
}

/// silx `findDimToKeep`: keep X when the data is wider (in ratio) than the
/// plot, else Y; X when either data range is unknown or degenerate.
pub fn find_dim_to_keep(
    width: f64,
    height: f64,
    x_range: Option<(f64, f64)>,
    y_range: Option<(f64, f64)>,
) -> KeepDim {
    let (Some(x), Some(y)) = (x_range, y_range) else {
        return KeepDim::X;
    };
    if y.1 - y.0 == 0.0 || height == 0.0 {
        return KeepDim::X;
    }
    if (x.1 - x.0) / (y.1 - y.0) > width / height {
        KeepDim::X
    } else {
        KeepDim::Y
    }
}

/// The keep-aspect step of silx `PlotWidget.setLimits` (PlotWidget.py:2785-2805):
/// grow one range about its centre to the plot ratio, so the requested box
/// stays inside the view. A plot without a size is left alone.
pub fn expand_to_aspect(
    (x_min, x_max, y_min, y_max): (f64, f64, f64, f64),
    area: Rect,
) -> (f64, f64, f64, f64) {
    let (w, h) = (area.width() as f64, area.height() as f64);
    if w <= 0.0 || h <= 0.0 {
        return (x_min, x_max, y_min, y_max);
    }
    let plot_ratio = h / w;
    let data_ratio = (y_max - y_min) / (x_max - x_min);
    if data_ratio < plot_ratio {
        let c = 0.5 * (y_min + y_max);
        let half = 0.5 * (x_max - x_min) * plot_ratio;
        (x_min, x_max, c - half, c + half)
    } else if data_ratio > plot_ratio {
        let c = 0.5 * (x_min + x_max);
        let half = 0.5 * (y_max - y_min) / plot_ratio;
        (c - half, c + half, y_min, y_max)
    } else {
        (x_min, x_max, y_min, y_max)
    }
}

/// silx `ensureAspectRatio` (`backends/utils.py`): recompute the other
/// dimension from `keep` so the data spans match the plot's pixel aspect,
/// about the centre of the range being rewritten. Keeping X also resets the
/// right axis to the same height; keeping Y leaves it. A plot of 2 px or less
/// in a dimension is left alone.
///
/// `keep` comes from the data range, not the limits, so the result is a
/// function of `(limits, area, keep)` that a resize can re-apply without the
/// range drifting.
/// `(x_min, x_max, y_min, y_max)` and the right-axis range.
pub type AspectFit = ((f64, f64, f64, f64), (f64, f64));

pub fn ensure_aspect_ratio(
    (x_min, x_max, y_min, y_max): (f64, f64, f64, f64),
    y2: (f64, f64),
    area: Rect,
    keep: KeepDim,
) -> AspectFit {
    let (w, h) = (area.width() as f64, area.height() as f64);
    if w <= 2.0 || h <= 2.0 {
        return ((x_min, x_max, y_min, y_max), y2);
    }
    match keep {
        KeepDim::Y => {
            let data_w = (y_max - y_min) * w / h;
            let c = 0.5 * (x_min + x_max);
            ((c - 0.5 * data_w, c + 0.5 * data_w, y_min, y_max), y2)
        }
        KeepDim::X => {
            let data_h = (x_max - x_min) * h / w;
            let c = 0.5 * (y_min + y_max);
            let c2 = 0.5 * (y2.0 + y2.1);
            let y2 = (c2 - 0.5 * data_h, c2 + 0.5 * data_h);
            ((x_min, x_max, c - 0.5 * data_h, c + 0.5 * data_h), y2)
        }
    }
}

/// Plot margins as fractions of the plot rect, silx `setAxesMargins`
/// (left, top, right, bottom). The data area is the plot rect inset by
/// `int(ratio * size)` pixels, as silx `GLPlotFrame.margins`; the title, axis
/// labels and ticks are drawn inside that inset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Margins {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Default for Margins {
    /// silx `PlotWidget` default `setAxesMargins(0.15, 0.1, 0.1, 0.15)`.
    fn default() -> Self {
        Margins {
            left: 0.15,
            top: 0.1,
            right: 0.1,
            bottom: 0.15,
        }
    }
}

impl Margins {
    /// No margins: the data area is the whole plot rect (silx
    /// `setAxesDisplayed(False)`).
    pub const ZERO: Margins = Margins {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    /// Inset `full` by `int(ratio * size)` pixels per side to get the data area.
    pub fn data_area(&self, full: Rect) -> Rect {
        let w = full.width();
        let h = full.height();
        Rect::from_min_max(
            pos2(
                full.left() + (self.left * w).trunc(),
                full.top() + (self.top * h).trunc(),
            ),
            pos2(
                full.right() - (self.right * w).trunc(),
                full.bottom() - (self.bottom * h).trunc(),
            ),
        )
    }
}

/// Linear mapping between data space and the data area's screen pixels.
///
/// Preconditions: each axis is non-degenerate (`max > min`; `min > 0` for log).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub x: Axis,
    pub y: Axis,
    /// Data-area rectangle in egui points (screen space).
    pub area: Rect,
}

impl Transform {
    /// The `[x, y]` axis scales, as the shaders and [`DataOffset::for_axes`] need them.
    pub fn axis_scales(&self) -> [Scale; 2] {
        [self.x.scale, self.y.scale]
    }

    /// Build a linear, non-inverted transform mapping the given limits into
    /// `area` (back-compatible constructor).
    pub fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64, area: Rect) -> Self {
        Self {
            x: Axis::linear(x_min, x_max),
            y: Axis::linear(y_min, y_max),
            area,
        }
    }

    /// Build a transform from explicit axes.
    pub fn with_axes(x: Axis, y: Axis, area: Rect) -> Self {
        Self { x, y, area }
    }

    /// Map data coordinates to screen pixels (egui points). The Y axis points up
    /// in data space, so its low value sits at the bottom of the area.
    pub fn data_to_pixel(&self, x: f64, y: f64) -> Pos2 {
        let (px, py) = self.data_to_pixel_f64(x, y);
        pos2(px as f32, py as f32)
    }

    /// Map screen pixels (egui points) back to data coordinates.
    pub fn pixel_to_data(&self, p: Pos2) -> (f64, f64) {
        self.pixel_to_data_f64(p.x as f64, p.y as f64)
    }

    fn data_to_pixel_f64(&self, x: f64, y: f64) -> (f64, f64) {
        let (left, right) = (self.area.left() as f64, self.area.right() as f64);
        let (top, bottom) = (self.area.top() as f64, self.area.bottom() as f64);
        let tx = self.x.norm(x);
        let ty = self.y.norm(y);
        let px = left + tx * (right - left);
        // ty = 0 (low) -> bottom, ty = 1 (high) -> top.
        let py = bottom + ty * (top - bottom);
        (px, py)
    }

    fn pixel_to_data_f64(&self, px: f64, py: f64) -> (f64, f64) {
        let (left, right) = (self.area.left() as f64, self.area.right() as f64);
        let (top, bottom) = (self.area.top() as f64, self.area.bottom() as f64);
        let tx = (px - left) / (right - left);
        let ty = (py - bottom) / (top - bottom);
        (self.x.denorm(tx), self.y.denorm(ty))
    }

    /// data→pixel [`RectTransform`] for the linear, non-inverted case (a
    /// convenience for affine chrome work). Not meaningful for log/inverted
    /// axes; use [`Transform::data_to_pixel`] there.
    pub fn rect_transform(&self) -> RectTransform {
        let from = Rect::from_min_max(
            pos2(self.x.min as f32, self.y.max as f32),
            pos2(self.x.max as f32, self.y.min as f32),
        );
        RectTransform::from_to(from, self.area)
    }

    /// Column-major transformed→NDC orthographic matrix for the wgpu shader, in
    /// f64. Maps each axis's `Axis::effective_range` to NDC `[-1, 1]` at
    /// `z = 0`, with the high edge of Y at `+1` (top) to match egui-wgpu's
    /// viewport. Affine, so it expresses linear and inverted axes exactly; for a
    /// log axis the producers must upload `log10`-mapped coordinates
    /// (`doc/design.md` §4·§13 A3). Equivalent to pygfx's
    /// `OrthographicCamera::show_rect`. GPU items compose their
    /// [`DataOffset`] into it before the single cast to f32.
    ///
    /// The result sits 1/128 physical pixel lower on screen than the exact
    /// mapping at `pixels_per_point`, so that an edge through a pixel centre
    /// rasterizes as in silx's y-up GL.
    pub fn ortho_matrix_f64(&self, pixels_per_point: f32) -> OrthoMatrix {
        let (ex0, ex1) = self.x.effective_range();
        let (ey0, ey1) = self.y.effective_range();
        let sx = 2.0 / (ex1 - ex0);
        let sy = 2.0 / (ey1 - ey0);
        let tx = -(ex1 + ex0) / (ex1 - ex0);
        let height_px = f64::from(self.area.height() * pixels_per_point);
        let shift = 2.0 * GL_TIE_SHIFT / height_px.max(1.0);
        let ty = -(ey1 + ey0) / (ey1 - ey0) - shift;
        [
            [sx, 0.0, 0.0, 0.0],
            [0.0, sy, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [tx, ty, 0.0, 1.0],
        ]
    }

    /// [`Self::ortho_matrix_f64`] rounded to f32, for consumers that need no
    /// data offset.
    pub fn ortho_matrix(&self, pixels_per_point: f32) -> [[f32; 4]; 4] {
        self.ortho_matrix_f64(pixels_per_point)
            .map(|c| c.map(|v| v as f32))
    }
}

/// Downward shift, in physical pixels, of the GPU data layer. silx rasterizes in GL's
/// y-up window (`BackendOpenGL.py:505-520` viewport), so an edge exactly through
/// a pixel centre (a keep-aspect image offset by half a pixel) resolves to the
/// other row than under wgpu's y-down top-left rule. The shift is above the
/// rasterizer's 1/256 px snapping and far below a visible offset.
pub(crate) const GL_TIE_SHIFT: f64 = 1.0 / 128.0;

/// Offset, in physical pixels, added to or taken from [`GL_TIE_SHIFT`] where an
/// image samples its texels. A texel edge exactly through a pixel centre is a
/// tie that the GPU settles by float noise. Measured on silx's GL, an image that
/// fills the viewport takes the lower texel and a partial one the upper; a
/// quarter of the 1/256 px snapping step makes ours do the same and stays below
/// the half step at which snapped geometry stops being a tie.
pub(crate) const IMAGE_TIE_BIAS: f64 = 1.0 / 1024.0;

/// Column-major data→NDC matrix in f64 (see [`Transform::ortho_matrix_f64`]).
pub type OrthoMatrix = [[f64; 4]; 4];

/// The one way data coordinates reach the GPU, as silx `GLPlotCurve.py:1194-1204`
/// does it: a GPU item keeps an f64 origin, uploads f32 vertices *relative* to
/// it ([`Self::relative`]) and draws with `ortho · translate(origin)` composed
/// in f64 and cast to f32 once ([`Self::compose`]). A raw f32 cast of data near
/// 1.8e9 (epoch seconds) would misplace vertices by tenths of a pixel.
///
/// A log axis takes `log10` of the raw coordinate in the shader, so its origin
/// must be zero: [`Self::for_axes`] drops the origin of log axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DataOffset {
    pub x: f64,
    pub y: f64,
}

/// The shader codes `[x, y]` for a pair of axis scales.
pub fn scale_codes(scales: [Scale; 2]) -> [u32; 2] {
    scales.map(Scale::shader_code)
}

impl DataOffset {
    /// An origin; a non-finite component (empty or all-NaN data) becomes 0.
    pub fn new(x: f64, y: f64) -> Self {
        let fin = |v: f64| if v.is_finite() { v } else { 0.0 };
        Self {
            x: fin(x),
            y: fin(y),
        }
    }

    /// This origin with the components of non-linear axes zeroed: the shader
    /// applies the scale to the raw coordinate, so an offset would be scaled too.
    pub fn for_axes(self, scales: [Scale; 2]) -> Self {
        let keep = |v: f64, s: Scale| if s == Scale::Linear { v } else { 0.0 };
        Self {
            x: keep(self.x, scales[0]),
            y: keep(self.y, scales[1]),
        }
    }

    /// A data point relative to the origin, as the f32 vertex the shader reads.
    pub fn relative(self, x: f64, y: f64) -> [f32; 2] {
        [(x - self.x) as f32, (y - self.y) as f32]
    }

    /// `ortho · translate(origin)`, composed in f64 and cast to f32 once.
    pub fn compose(self, ortho: &OrthoMatrix) -> [[f32; 4]; 4] {
        let mut m = *ortho;
        for r in 0..4 {
            m[3][r] = ortho[0][r] * self.x + ortho[1][r] * self.y + ortho[3][r];
        }
        m.map(|c| c.map(|v| v as f32))
    }
}

/// Float32 safe lower bound, mirroring silx `_utils/panzoom.py`
/// `FLOAT32_SAFE_MIN`. Linear-axis limits are kept inside `[FLOAT32_SAFE_MIN,
/// FLOAT32_SAFE_MAX]` so that span subtractions (`max - min`) do not overflow
/// float32 downstream in the shaders.
pub const FLOAT32_SAFE_MIN: f64 = -1e37;
/// Float32 safe upper bound, mirroring silx `FLOAT32_SAFE_MAX`.
pub const FLOAT32_SAFE_MAX: f64 = 1e37;
/// Smallest positive normal float32 (`numpy.finfo(numpy.float32).tiny`),
/// mirroring silx `FLOAT32_MINPOS`. The lower clamp bound on a log axis (where
/// the min must stay strictly positive).
pub const FLOAT32_MINPOS: f64 = 1.1754943508222875e-38;

/// Clamp one axis range into the float32-safe window and repair degenerate
/// ranges, mirroring silx `_utils/panzoom.checkAxisLimits` (panzoom.py:49-75).
/// This is the single repair every limits adoption funnels through — gesture
/// commits and reset-zoom refits alike — matching silx `setLimits`, whose
/// first step is per-axis `_checkLimits` (`PlotWidget.py:2705-2712`).
///
/// Both bounds are clamped to `[lower, FLOAT32_SAFE_MAX]`, where `lower` is
/// [`FLOAT32_MINPOS`] on a log axis (`is_log == true`) and [`FLOAT32_SAFE_MIN`]
/// otherwise. If the clamp leaves `max < min` the two are swapped. A range
/// whose scaled span (log10 on a log axis) is under [`FLOAT32_MINPOS`] is
/// degenerate, not only `max == min` as in silx: [`Transform::ortho_matrix_f64`]
/// divides by that span before its one cast to f32, which then overflows and
/// draws nothing. A degenerate range is expanded about its middle `v` the way
/// silx expands `max == min`:
/// - `v == 0` → `(-0.1, 0.1)`
/// - `v < 0`  → `(max(v * 1.1, FLOAT32_SAFE_MIN), v * 0.9)`
/// - `v > 0`  → `(v * 0.9, min(v * 1.1, FLOAT32_SAFE_MAX))`
///
/// When that ±10% is still degenerate, `v` counts as 0 (`|v| < 5 ·
/// FLOAT32_MINPOS` on a linear axis; never on a log axis, whose ±10% spans
/// `log10(1.1 / 0.9)`).
///
/// A `NaN` bound clamps to `lower`, unlike silx where `numpy.clip` passes the
/// NaN through (a broken window); this port keeps the result finite and ordered.
pub fn clamp_axis_limits(min: f64, max: f64, is_log: bool) -> (f64, f64) {
    let lower = if is_log {
        FLOAT32_MINPOS
    } else {
        FLOAT32_SAFE_MIN
    };
    let clip = |v: f64| -> f64 {
        // numpy.clip with a NaN input yields the NaN, but silx's downstream
        // expects a finite ordered range; map NaN to the lower bound so the
        // window is always usable.
        if v.is_nan() {
            lower
        } else {
            v.clamp(lower, FLOAT32_SAFE_MAX)
        }
    };
    let projectable = |lo: f64, hi: f64| {
        let span = if is_log {
            hi.log10() - lo.log10()
        } else {
            hi - lo
        };
        span >= FLOAT32_MINPOS
    };
    let mut vmin = clip(min);
    let mut vmax = clip(max);

    if vmax < vmin {
        std::mem::swap(&mut vmin, &mut vmax);
    }
    if !projectable(vmin, vmax) {
        let v = vmin + 0.5 * (vmax - vmin);
        let expanded = if v < 0.0 {
            ((v * 1.1).max(FLOAT32_SAFE_MIN), v * 0.9)
        } else {
            (v * 0.9, (v * 1.1).min(FLOAT32_SAFE_MAX))
        };
        (vmin, vmax) = if projectable(expanded.0, expanded.1) {
            expanded
        } else {
            (-0.1, 0.1)
        };
    }
    (vmin, vmax)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A deliberately asymmetric, off-origin setup to catch sign/offset bugs.
    fn sample() -> Transform {
        let area = Rect::from_min_max(pos2(100.0, 20.0), pos2(420.0, 260.0));
        Transform::new(-3.0, 5.0, 10.0, 50.0, area)
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn corners_map_with_y_flip() {
        let t = sample();
        // (x_min, y_min) -> (left, bottom)
        let (px, py) = t.data_to_pixel_f64(-3.0, 10.0);
        assert!(
            close(px, 100.0, 1e-9) && close(py, 260.0, 1e-9),
            "{px},{py}"
        );
        // (x_max, y_max) -> (right, top)
        let (px, py) = t.data_to_pixel_f64(5.0, 50.0);
        assert!(close(px, 420.0, 1e-9) && close(py, 20.0, 1e-9), "{px},{py}");
        // center -> area center
        let (px, py) = t.data_to_pixel_f64(1.0, 30.0);
        assert!(
            close(px, 260.0, 1e-9) && close(py, 140.0, 1e-9),
            "{px},{py}"
        );
    }

    #[test]
    fn round_trip_is_identity_f64() {
        let t = sample();
        for &(x, y) in &[
            (-3.0, 10.0),
            (5.0, 50.0),
            (1.0, 30.0),
            (-1.25, 42.0),
            (4.9, 11.1),
        ] {
            let (px, py) = t.data_to_pixel_f64(x, y);
            let (rx, ry) = t.pixel_to_data_f64(px, py);
            assert!(
                close(rx, x, 1e-9) && close(ry, y, 1e-9),
                "{x},{y} -> {rx},{ry}"
            );
        }
    }

    #[test]
    fn round_trip_through_pos2_is_close() {
        // f32 Pos2 loses precision; tolerance is small relative to the data span.
        let t = sample();
        for &(x, y) in &[(-1.25, 42.0), (4.9, 11.1), (0.0, 25.0)] {
            let (rx, ry) = t.pixel_to_data(t.data_to_pixel(x, y));
            assert!(
                close(rx, x, 1e-3) && close(ry, y, 1e-3),
                "{x},{y} -> {rx},{ry}"
            );
        }
    }

    #[test]
    fn rect_transform_agrees_with_data_to_pixel() {
        let t = sample();
        let rt = t.rect_transform();
        for &(x, y) in &[(-3.0, 10.0), (5.0, 50.0), (1.0, 30.0)] {
            let a = t.data_to_pixel(x, y);
            let b = rt.transform_pos(pos2(x as f32, y as f32));
            assert!(
                (a.x - b.x).abs() <= 1e-3 && (a.y - b.y).abs() <= 1e-3,
                "{a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn ortho_matrix_maps_limits_to_ndc() {
        let t = sample();
        let m = t.ortho_matrix(1.0);
        // Apply column-major matrix to (x, y, 0, 1): clip = m * v.
        let apply = |x: f32, y: f32| -> (f32, f32) {
            let cx = m[0][0] * x + m[1][0] * y + m[3][0];
            let cy = m[0][1] * x + m[1][1] * y + m[3][1];
            let cy = cy + (2.0 * GL_TIE_SHIFT) as f32 / t.area.height();
            (cx, cy)
        };
        let approx = |a: f32, b: f32| (a - b).abs() <= 1e-5;
        let (cx, cy) = apply(-3.0, 10.0);
        assert!(approx(cx, -1.0) && approx(cy, -1.0), "{cx},{cy}");
        let (cx, cy) = apply(5.0, 50.0);
        assert!(approx(cx, 1.0) && approx(cy, 1.0), "{cx},{cy}");
        let (cx, cy) = apply(1.0, 30.0);
        assert!(approx(cx, 0.0) && approx(cy, 0.0), "{cx},{cy}");
    }

    #[test]
    fn margins_inset_full_rect() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
        let m = Margins {
            left: 0.1,
            top: 0.2,
            right: 0.05,
            bottom: 0.0,
        };
        let area = m.data_area(full);
        assert_eq!(area.left(), 20.0);
        assert_eq!(area.top(), 20.0);
        assert_eq!(area.right(), 190.0);
        assert_eq!(area.bottom(), 100.0);
    }

    #[test]
    fn axis_norm_denorm_round_trip_all_scales() {
        let axes = [
            Axis::linear(-3.0, 5.0),
            Axis {
                min: -3.0,
                max: 5.0,
                scale: Scale::Linear,
                inverted: true,
            },
            Axis {
                min: 1.0,
                max: 1000.0,
                scale: Scale::Log10,
                inverted: false,
            },
            Axis {
                min: 1.0,
                max: 1000.0,
                scale: Scale::Log10,
                inverted: true,
            },
        ];
        for axis in axes {
            for &v in &[axis.min, axis.max, axis.denorm(0.5), axis.denorm(0.27)] {
                let t = axis.norm(v);
                let back = axis.denorm(t);
                assert!((back - v).abs() <= 1e-9 * v.abs().max(1.0), "{axis:?}: {v}");
            }
        }
    }

    #[test]
    fn scale_apply_revert_follow_silx_axis_scale() {
        // silx `_utils/axis_scale.py`: apply / revert / isValid per scale.
        for v in [-1e6, -3.5, -1.0, 0.0, 0.25, 1.0, 2.0, 1e3] {
            assert_eq!(Scale::Linear.apply(v), v);
            assert_eq!(Scale::Linear.revert(v), v);
            assert!(Scale::Linear.is_valid(v));
            assert!(Scale::Asinh.is_valid(v));
            assert!(close(Scale::Asinh.apply(v), v.asinh(), 1e-12));
            let back = Scale::Asinh.revert(Scale::Asinh.apply(v));
            assert!(close(back, v, 1e-9 * v.abs().max(1.0)), "asinh {v}: {back}");
        }
        assert!(close(Scale::Log10.apply(1000.0), 3.0, 1e-12));
        assert!(close(Scale::Log10.revert(3.0), 1000.0, 1e-9));
        // Log of a non-positive value is NaN, and invalid.
        assert!(Scale::Log10.apply(0.0).is_nan() && Scale::Log10.apply(-2.0).is_nan());
        assert!(!Scale::Log10.is_valid(0.0) && Scale::Log10.is_valid(1e-30));
        // No scale accepts a non-finite value.
        for sc in [Scale::Linear, Scale::Log10, Scale::Asinh] {
            assert!(!sc.is_valid(f64::NAN) && !sc.is_valid(f64::INFINITY));
        }
    }

    #[test]
    fn asinh_axis_is_odd_about_zero_and_round_trips() {
        let a = Axis {
            min: -1000.0,
            max: 1000.0,
            scale: Scale::Asinh,
            inverted: false,
        };
        assert!(close(a.norm(0.0), 0.5, 1e-12));
        assert!(close(a.norm(-1000.0), 0.0, 1e-12) && close(a.norm(1000.0), 1.0, 1e-12));
        assert!(close(a.norm(10.0) + a.norm(-10.0), 1.0, 1e-12));
        // asinh compresses: 10 sits far above linear's 0.505.
        assert!(a.norm(10.0) > 0.6);
        let (lo, hi) = a.effective_range();
        assert!(
            close(lo, 1000f64.asinh().copysign(-1.0), 1e-12) && close(hi, 1000f64.asinh(), 1e-12)
        );
        for axis in [
            a,
            Axis {
                inverted: true,
                ..a
            },
        ] {
            for v in [-1000.0, -7.0, 0.0, 3.0, 1000.0] {
                assert!(close(axis.denorm(axis.norm(v)), v, 1e-9 * v.abs().max(1.0)));
            }
        }
    }

    #[test]
    fn inverted_axis_flips_endpoints() {
        let a = Axis::linear(0.0, 10.0);
        let b = Axis {
            inverted: true,
            ..a
        };
        assert!(close(a.norm(0.0), 0.0, 1e-12) && close(a.norm(10.0), 1.0, 1e-12));
        assert!(close(b.norm(0.0), 1.0, 1e-12) && close(b.norm(10.0), 0.0, 1e-12));
    }

    #[test]
    fn log_axis_maps_decades_evenly() {
        let a = Axis {
            min: 1.0,
            max: 1000.0,
            scale: Scale::Log10,
            inverted: false,
        };
        // Three decades -> 10 at 1/3, 100 at 2/3.
        assert!(close(a.norm(1.0), 0.0, 1e-12));
        assert!(close(a.norm(10.0), 1.0 / 3.0, 1e-12));
        assert!(close(a.norm(100.0), 2.0 / 3.0, 1e-12));
        assert!(close(a.norm(1000.0), 1.0, 1e-12));
    }

    #[test]
    fn ensure_aspect_ratio_rewrites_the_other_dimension_about_its_centre() {
        // silx `ensureAspectRatio` on a 200x100 plot, square limits.
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
        let (l, y2) = ensure_aspect_ratio((0.0, 10.0, 0.0, 10.0), (0.0, 4.0), area, KeepDim::Y);
        assert_eq!((l, y2), ((-5.0, 15.0, 0.0, 10.0), (0.0, 4.0)));
        let (l, y2) = ensure_aspect_ratio((0.0, 10.0, 0.0, 10.0), (0.0, 4.0), area, KeepDim::X);
        assert_eq!((l, y2), ((0.0, 10.0, 2.5, 7.5), (-0.5, 4.5)));
    }

    #[test]
    fn ensure_aspect_ratio_is_idempotent_and_skips_tiny_plots() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(150.0, 300.0));
        let once = ensure_aspect_ratio((0.0, 4.0, -2.0, 2.0), (0.0, 1.0), area, KeepDim::X);
        assert_eq!(
            ensure_aspect_ratio(once.0, (0.0, 1.0), area, KeepDim::X),
            once
        );
        let tiny = Rect::from_min_max(pos2(0.0, 0.0), pos2(2.0, 100.0));
        assert_eq!(
            ensure_aspect_ratio((0.0, 1.0, 0.0, 1.0), (0.0, 1.0), tiny, KeepDim::X).0,
            (0.0, 1.0, 0.0, 1.0)
        );
    }

    #[test]
    fn find_dim_to_keep_follows_the_data_ratio() {
        assert_eq!(
            find_dim_to_keep(450.0, 300.0, Some((0.0, 10.0)), Some((0.0, 1.0))),
            KeepDim::X
        );
        assert_eq!(
            find_dim_to_keep(450.0, 300.0, Some((0.0, 1.0)), Some((0.0, 10.0))),
            KeepDim::Y
        );
        assert_eq!(
            find_dim_to_keep(450.0, 300.0, None, Some((0.0, 1.0))),
            KeepDim::X
        );
        assert_eq!(
            find_dim_to_keep(450.0, 300.0, Some((0.0, 1.0)), Some((2.0, 2.0))),
            KeepDim::X
        );
    }

    #[test]
    fn inverted_ortho_flips_ndc() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let t = Transform::with_axes(
            Axis {
                inverted: true,
                ..Axis::linear(0.0, 10.0)
            },
            Axis::linear(0.0, 10.0),
            area,
        );
        let m = t.ortho_matrix(1.0);
        let ndc_x = |x: f32| m[0][0] * x + m[3][0];
        // x_min now maps to +1 and x_max to -1 (flipped).
        assert!((ndc_x(0.0) - 1.0).abs() <= 1e-5);
        assert!((ndc_x(10.0) + 1.0).abs() <= 1e-5);
    }

    /// silx draws in GL's y-up window, where an edge through a pixel centre
    /// belongs to the other row than under wgpu's y-down top-left rule.
    #[test]
    fn ortho_matrix_breaks_pixel_centre_ties_as_gl_does() {
        let area = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(436.0, 424.0));
        for inverted in [false, true] {
            let y = Axis {
                inverted,
                ..Axis::linear(0.0, 424.0)
            };
            let t = Transform::with_axes(Axis::linear(0.0, 436.0), y, area);
            // The tie rule is the rasterizer's, so the shift is the same in
            // physical pixels at every pixels-per-point.
            for ppp in [1.0, 2.0] {
                let m = t.ortho_matrix_f64(ppp);
                for row in [48.5, 375.5] {
                    let at = row / f64::from(ppp);
                    let data = if inverted { at } else { 424.0 - at };
                    let screen = (1.0 - (m[1][1] * data + m[3][1])) * 212.0 * f64::from(ppp);
                    let below = screen - row;
                    assert!(
                        (1.0 / 256.0..1.0 / 100.0).contains(&below),
                        "{ppp}: {below}"
                    );
                }
            }
        }
    }

    #[test]
    fn data_offset_compose_matches_absolute_projection() {
        let t = Transform::with_axes(
            Axis::linear(1.795e9, 1.795e9 + 258_600.0),
            Axis::linear(-3.0, 7.0),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(480.0, 320.0)),
        );
        let ortho = t.ortho_matrix_f64(1.0);
        let off = DataOffset::new(1.795e9 + 100.0, 0.5);
        let m = off.compose(&ortho);
        let (x, y) = (1.795e9 + 129_300.0, 2.0);
        let [rx, ry] = off.relative(x, y);
        let ndc_x = m[0][0] * rx + m[3][0];
        let ndc_y = m[1][1] * ry + m[3][1];
        let want_x = ortho[0][0] * x + ortho[3][0];
        let want_y = ortho[1][1] * y + ortho[3][1];
        // Half an NDC unit is 240 px: 1e-4 px is 4e-7 NDC.
        assert!(
            (f64::from(ndc_x) - want_x).abs() < 4e-7,
            "{ndc_x} vs {want_x}"
        );
        assert!((f64::from(ndc_y) - want_y).abs() < 4e-7);
    }

    #[test]
    fn data_offset_for_axes_zeroes_log_axes_only() {
        let o = DataOffset::new(5.0, 7.0).for_axes([Scale::Log10, Scale::Linear]);
        assert_eq!((o.x, o.y), (0.0, 7.0));
        assert_eq!(
            DataOffset::new(f64::NAN, f64::INFINITY),
            DataOffset::default()
        );
    }
}
