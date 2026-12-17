//! The plot model.
//!
//! Holds the identifier, data-area background, data limits, margins, and the
//! optional colormap used to draw the colorbar. The item list, log/inverted
//! axis flags, and dirty tracking are added in later steps
//! (`doc/design.md` §1·§4·§11).

use egui::{Color32, Rect};

use crate::core::backend::ItemHandle;
use crate::core::colormap::Colormap;
use crate::core::dtime_ticks::TimeZone;
use crate::core::items::LineStyle;
use crate::core::marker::Marker;
use crate::core::roi::{DEFAULT_ROI_COLOR, ManagedRoi};
use crate::core::shape::{DrawSeq, Line, Shape};
use crate::core::transform::{
    AspectFit, Axis, AxisSide, KeepDim, Margins, Scale, Transform, clamp_axis_limits,
    ensure_aspect_ratio, expand_to_aspect, find_dim_to_keep,
};
use crate::core::triangles::Triangles;

/// Per-axis pan/zoom range constraints mirroring silx
/// `Axis.setRangeConstraints` / `Axis.setLimitsConstraints`.
///
/// All fields are optional; `None` means unconstrained. Applied by the
/// interaction helpers after every pan/zoom so the display range always
/// satisfies all set constraints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisConstraints {
    /// Minimum allowed span (display range). Prevents zooming in past this.
    pub min_range: Option<f64>,
    /// Maximum allowed span (display range). Prevents zooming out past this.
    pub max_range: Option<f64>,
    /// Minimum allowed lower bound. Prevents panning the view below this value.
    pub min_pos: Option<f64>,
    /// Maximum allowed upper bound. Prevents panning the view above this value.
    pub max_pos: Option<f64>,
}

impl AxisConstraints {
    /// Return `(lo, hi)` clamped so all set constraints are satisfied. The
    /// span is corrected first (centered on the current midpoint), then the
    /// position window is clamped.
    ///
    /// Mirrors silx `ViewConstraints` (`_utils/panzoom.py`) with
    /// `allow_scaling=True` — the only mode rsplot uses, since [`apply`]
    /// runs after every pan/zoom. Two silx mechanisms are reproduced:
    ///
    /// - The `update` sanity check (panzoom.py:297-305): when `max_range`,
    ///   `min_pos` and `max_pos` are all set, the maximum span can never
    ///   exceed the `[min_pos, max_pos]` window width, so `max_range` is
    ///   capped to it.
    /// - The `normalize` position clamp (panzoom.py:337-363): when **both**
    ///   ends fall outside `[min_pos, max_pos]` the view is wider than the
    ///   window, so it snaps to exactly `[min_pos, max_pos]` (the span adapts
    ///   to fit — silx's "adaptive expansion"). When only one end is out, the
    ///   whole window shifts to pull that end back in bounds.
    ///
    /// [`apply`]: AxisConstraints::apply
    pub fn apply(self, lo: f64, hi: f64) -> (f64, f64) {
        let mut span = hi - lo;
        if span <= 0.0 {
            return (lo, hi);
        }

        // 1. Cap the max span to the position window when both bounds and a
        //    max range are set (silx ViewConstraints.update, panzoom.py:297-305).
        let mut effective_max_range = self.max_range;
        if let (Some(max_range), Some(min_pos), Some(max_pos)) =
            (self.max_range, self.min_pos, self.max_pos)
        {
            effective_max_range = Some(max_range.min(max_pos - min_pos));
        }

        // 2. Clamp the span.
        if let Some(min) = self.min_range
            && span < min
        {
            span = min;
        }
        if let Some(max) = effective_max_range
            && span > max
        {
            span = max;
        }

        // 3. Re-center the clamped span on the original midpoint, only when
        //    the span changed (silx edits bounds only to satisfy a constraint).
        let (mut new_lo, mut new_hi) = if span == hi - lo {
            (lo, hi)
        } else {
            let mid = (lo + hi) * 0.5;
            (mid - span * 0.5, mid + span * 0.5)
        };

        // 4. Clamp the position window (silx ViewConstraints.normalize,
        //    panzoom.py:337-363). Both ends out -> snap to the window so the
        //    span shrinks to fit; one end out -> shift the window to pull it in.
        let below = self.min_pos.filter(|&min_pos| new_lo < min_pos);
        let above = self.max_pos.filter(|&max_pos| new_hi > max_pos);
        match (below, above) {
            (Some(min_pos), Some(max_pos)) => {
                new_lo = min_pos;
                new_hi = max_pos;
            }
            (Some(min_pos), None) => {
                let shift = min_pos - new_lo;
                new_lo += shift;
                new_hi += shift;
            }
            (None, Some(max_pos)) => {
                let shift = max_pos - new_hi;
                new_lo += shift;
                new_hi += shift;
            }
            (None, None) => {}
        }

        // 5. Final sanity — keep lo < hi even if constraints are contradictory.
        if new_lo >= new_hi {
            return (lo, hi);
        }

        (new_lo, new_hi)
    }

    /// `true` when all fields are `None` (no constraints set).
    pub fn is_unconstrained(self) -> bool {
        self.min_range.is_none()
            && self.max_range.is_none()
            && self.min_pos.is_none()
            && self.max_pos.is_none()
    }
}

/// Appearance of the crosshair cursor (silx `setGraphCursor(flag, color,
/// linewidth, linestyle)`; defaults unset, 1, solid: the plot's
/// [`Plot::data_foreground`], silx's black on its white plot).
#[derive(Clone, Debug, PartialEq)]
pub struct GraphCursor {
    pub color: crate::core::color::ItemColor,
    /// Line width in device pixels: silx's OpenGL backend passes it straight to
    /// `glLineWidth` (BackendOpenGL.py:815).
    pub linewidth: f32,
    pub linestyle: crate::core::items::LineStyle,
}

impl Default for GraphCursor {
    fn default() -> Self {
        Self {
            color: crate::core::color::ItemColor::UNSET,
            linewidth: 1.0,
            linestyle: crate::core::items::LineStyle::Solid,
        }
    }
}

/// Identifier for a single `Plot` instance.
///
/// `egui_wgpu`'s `callback_resources` is a global type map, so multi-plot keeps
/// per-plot GPU state separated by `PlotId` (`doc/design.md` §3.1·§12). The
/// current steps handle a single plot, so no separation map exists yet.
pub type PlotId = u64;

/// Whether the X axis lays out regular numeric ticks or date-time ticks,
/// mirroring silx `items.axis.TickMode` (`items/axis.py:43-47`). In silx only
/// `XAxis` overrides `getTickMode` / `setTickMode` (`items/axis.py:391-403`),
/// backed by `setXAxisTimeSeries`; `YAxis` inherits the base
/// `Axis.setTickMode`, which raises `NotImplementedError` — there is no
/// `setYAxisTimeSeries`. So the time-series tick mode is an X-axis-only concept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TickMode {
    /// Ticks are regular numbers (silx `TickMode.DEFAULT = 0`). Zero behavior
    /// change from the pre-existing numeric tick layout.
    #[default]
    Numeric,
    /// Ticks are date-times: the axis data values are epoch seconds (UTC) and
    /// labels are formatted via [`crate::core::dtime_ticks`] (silx
    /// `TickMode.TIME_SERIES = 1`).
    TimeSeries,
}

/// Grid lines drawn in the plot data area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphGrid {
    /// No grid lines. silx `PlotWidget` starts here (`PlotWidget.py:435`,
    /// `self._grid = None`) — no grid until the user toggles `GridAction`.
    #[default]
    None,
    /// Major tick grid lines only.
    Major,
    /// silx's "both". It draws as [`Self::Major`]: the OpenGL backend has no
    /// sub-tick grid (`BackendOpenGL.setGraphGrid`, BackendOpenGL.py:1627-1629).
    MajorAndMinor,
}

impl GraphGrid {
    /// Whether major grid lines are drawn.
    pub fn major(self) -> bool {
        matches!(self, Self::Major | Self::MajorAndMinor)
    }
}

/// Resolve the label to display on an axis, mirroring silx
/// `items/axis.py:187-218` (`Axis.getLabel` / `_setCurrentLabel`): the active
/// item's per-axis label is shown when one is set, otherwise it falls back to
/// the axis' own default label, otherwise an empty string.
///
/// `default_label` is the axis' own label (silx `_defaultLabel`, set via
/// `setGraphXLabel`); `active_label` is the active curve/image's label for this
/// axis (silx `getXLabel`/`getYLabel`). silx `_setActiveItem` calls
/// `_setCurrentLabel(activeLabel)`, which displays `activeLabel` when non-empty
/// and otherwise falls back to `_defaultLabel` — so the active curve's label
/// *overrides* the graph default when present. A `Some("")` is treated the same
/// as `None` (silx `_setCurrentLabel` treats an empty string as "no label").
pub fn resolved_axis_label(default_label: Option<&str>, active_label: Option<&str>) -> String {
    fn non_empty(s: Option<&str>) -> Option<&str> {
        s.filter(|l| !l.is_empty())
    }
    non_empty(active_label)
        .or(non_empty(default_label))
        .unwrap_or("")
        .to_string()
}

/// The plot's redraw-dirty state, mirroring silx `PlotWidget._dirty`
/// (`_getDirtyPlot` returns `False | "overlay" | True`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DirtyState {
    /// Nothing changed since the last replot (silx `False`).
    #[default]
    Clean,
    /// Only the overlay changed; just the overlay needs redrawing
    /// (silx `"overlay"`).
    Overlay,
    /// The full plot needs redrawing (silx `True`).
    Full,
}

/// The full data range of a plot, mirroring silx `_PlotDataRange`
/// (`PlotWidget.getDataRange`). Each member is the `(min, max)` data bounds for
/// that axis, or `None` when no data is associated with the axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DataRange {
    /// X-axis data bounds, or `None` when no item drives the X axis.
    pub x: Option<(f64, f64)>,
    /// Left Y-axis data bounds.
    pub y: Option<(f64, f64)>,
    /// Right (y2) Y-axis data bounds.
    pub y2: Option<(f64, f64)>,
}

/// One of the additional stacked Y axes beyond the built-in left axis
/// (`Plot::limits`) and right axis (`Plot::y2`), backing [`crate::YAxis::Extra`]
/// (`Plot::extra`). Each carries its own data range, scale, on-screen side,
/// autoscale flag, and label — the per-axis state the left/right axes spread
/// across dedicated `Plot` fields, generalized to N axes for silx-style
/// multi-axis plots. Curves bound to an axis with no `range` fall back to the
/// left transform (so they still draw).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraAxis {
    /// Data range `(min, max)`, or `None` until set explicitly or autoscaled.
    pub range: Option<(f64, f64)>,
    /// Linear or log10 scale, independent of the left/right axes.
    pub scale: Scale,
    /// Which gutter the ticks and label are drawn in; same-side extra axes stack
    /// outward in creation order.
    pub side: AxisSide,
    /// Whether this axis refits to its curves' data on reset-zoom (silx
    /// per-axis `setAutoScale`). Defaults to `true`.
    pub autoscale: bool,
    /// Axis label drawn rotated in the gutter outside the ticks, or `None`.
    pub label: Option<String>,
}

impl ExtraAxis {
    /// A linear, autoscaling extra axis on `side` with no range or label yet.
    pub fn new(side: AxisSide) -> Self {
        Self {
            range: None,
            scale: Scale::Linear,
            side,
            autoscale: true,
            label: None,
        }
    }
}

/// Per-side data-margin ratios added around the visible data on reset-zoom
/// (silx `PlotWidget.setDataMargins` / `_utils.addMarginsToLimits`).
///
/// Each field is a ratio of the data range applied to one limit. silx names
/// these `(xMinMargin, xMaxMargin, yMinMargin, yMaxMargin)`; the field names
/// here keep that axis/side mapping explicit:
///
/// - `x_min` — the X lower (left) side,
/// - `x_max` — the X upper (right) side,
/// - `y_min` — the Y lower (bottom) side,
/// - `y_max` — the Y upper (top) side.
///
/// The Y margins also apply to the y2 axis, matching silx (the y2 branch in
/// `addMarginsToLimits` reuses `yMinMargin`/`yMaxMargin`). Zero by default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DataMargins {
    /// X lower (left) margin ratio.
    pub x_min: f64,
    /// X upper (right) margin ratio.
    pub x_max: f64,
    /// Y lower (bottom) margin ratio.
    pub y_min: f64,
    /// Y upper (top) margin ratio.
    pub y_max: f64,
}

impl DataMargins {
    /// Expand `(lo, hi)` on a single axis by the low/high ratios in the axis
    /// scale space, mirroring silx `_addMargins` (`_utils/__init__.py`): limits
    /// invalid on the scale (a non-positive log bound) and results outside its
    /// safe range leave the limits unchanged.
    pub(crate) fn expand_axis(
        lo: f64,
        hi: f64,
        low_ratio: f64,
        high_ratio: f64,
        scale: Scale,
    ) -> (f64, f64) {
        if !scale.is_valid(lo) || !scale.is_valid(hi) {
            return (lo, hi);
        }
        let (s_lo, s_hi) = (scale.apply(lo), scale.apply(hi));
        let range = s_hi - s_lo;
        let new_lo = scale.revert(s_lo - low_ratio * range);
        let new_hi = scale.revert(s_hi + high_ratio * range);
        if scale.in_safe_range(new_lo) && scale.in_safe_range(new_hi) {
            (new_lo, new_hi)
        } else {
            (lo, hi)
        }
    }
}

/// silx `DEFAULT_PLOT_CURVE_COLORS` (`_config.py:86`): the matplotlib 2.0 cycle.
const DEFAULT_CURVE_COLORS: [(u8, u8, u8); 10] = [
    (0x1f, 0x77, 0xb4),
    (0xff, 0x7f, 0x0e),
    (0x2c, 0xa0, 0x2c),
    (0xd6, 0x27, 0x28),
    (0x94, 0x67, 0xbd),
    (0x8c, 0x56, 0x4b),
    (0xe3, 0x77, 0xc2),
    (0x7f, 0x7f, 0x7f),
    (0xbc, 0xbd, 0x22),
    (0x17, 0xbe, 0xcf),
];

/// silx `PlotWidget._styleList`: the line styles tried once the colours run out.
const CURVE_CYCLE_STYLES: [LineStyle; 4] = [
    LineStyle::Solid,
    LineStyle::Dashed,
    LineStyle::DashDot,
    LineStyle::Dotted,
];

/// The colour and line style given to curves added without them (silx
/// `PlotWidget._colorIndex`/`_styleIndex`/`_getColorAndStyle`).
#[derive(Clone, Debug, Default)]
pub struct CurveColorCycle {
    color_index: usize,
    style_index: usize,
    /// The colour list (silx `_defaultColors`); `None` is
    /// `DEFAULT_PLOT_CURVE_COLORS`.
    colors: Option<Vec<Color32>>,
}

impl CurveColorCycle {
    /// The colours the cycle draws from (silx `getDefaultColors`).
    pub fn colors(&self) -> Vec<Color32> {
        match &self.colors {
            Some(colors) => colors.clone(),
            None => DEFAULT_CURVE_COLORS
                .iter()
                .map(|&(r, g, b)| Color32::from_rgb(r, g, b))
                .collect(),
        }
    }

    /// Replace the colour list and restart the cycle (silx `setDefaultColors`);
    /// `None` restores the silx defaults. An empty list is refused (`false`):
    /// silx would raise on the first curve.
    pub fn set_colors(&mut self, colors: Option<Vec<Color32>>) -> bool {
        if colors.as_ref().is_some_and(Vec::is_empty) {
            return false;
        }
        self.colors = colors;
        self.color_index = 0;
        self.style_index = 0;
        true
    }

    /// Start again from the first colour and the solid style (silx
    /// `_resetColorAndStyle`).
    pub fn reset(&mut self) {
        self.color_index = 0;
        self.style_index = 0;
    }

    /// The style the cycle is on, without advancing it (silx
    /// `_styleList[_styleIndex]`, used for curves added with a colour).
    pub fn current_style(&self) -> LineStyle {
        CURVE_CYCLE_STYLES[self.style_index].clone()
    }

    /// The next colour and style. Colours are looped first, then styles. A colour
    /// equal to `skip` (silx: the active-curve colour) is passed over for the
    /// next one; `plot_lines == false` gives [`LineStyle::None`].
    pub fn next(&mut self, skip: Option<Color32>, plot_lines: bool) -> (Color32, LineStyle) {
        let palette = self.colors();
        let n = palette.len();
        // silx: "handle list length updated".
        if self.color_index >= n {
            self.color_index = 0;
        }
        let mut picked = None;
        // One pass over the colours at most: silx would recurse forever on a
        // palette made only of the skipped colour.
        for _ in 0..n {
            let color = palette[self.color_index];
            let style = CURVE_CYCLE_STYLES[self.style_index].clone();
            self.color_index += 1;
            if self.color_index >= n {
                self.color_index = 0;
                self.style_index = (self.style_index + 1) % CURVE_CYCLE_STYLES.len();
            }
            picked = Some((color, style));
            if Some(color) != skip {
                break;
            }
        }
        let (color, style) = picked.expect("palette is not empty");
        (color, if plot_lines { style } else { LineStyle::None })
    }
}

/// One ROI taken out of [`Plot::rois`], for the owner to report; later ROIs
/// have shifted down by one.
#[derive(Clone, Debug, PartialEq)]
pub struct RoiRemoval {
    /// Where the ROI sat just before this removal.
    pub index: usize,
    /// It was the current ROI, so no ROI is current now.
    pub was_current: bool,
    /// The ROI taken out.
    pub roi: ManagedRoi,
}

impl RoiRemoval {
    /// Where the ROI at `index` sits after removing the ones at `removed`, in
    /// order; `None` if one of them took it.
    pub(crate) fn shift(removed: &[usize], index: usize) -> Option<usize> {
        removed.iter().try_fold(index, |i, r| match i.cmp(r) {
            std::cmp::Ordering::Less => Some(i),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(i - 1),
        })
    }
}

/// The silx backend a plot is drawn by. `PlotWidget` defaults to OpenGL;
/// `ColormapDialog`'s histogram plot takes matplotlib's, the `silx._config`
/// default, so everything the two draw differently follows this one value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BackendLook {
    #[default]
    OpenGl,
    Matplotlib,
}

/// The settings of the side colorbar (silx `PlotWindow.getColorBarWidget()`),
/// kept across the colormaps it follows. The interactive histogram colorbar,
/// which silx lacks, takes none of them.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorBarSettings {
    /// Title drawn along the bar, widening its column; empty hides it (silx
    /// `ColorBarWidget.setLegend`).
    pub legend: String,
    /// Whether the min/max end labels show (silx `setMinMaxVisible`).
    pub min_max_visible: bool,
    /// Fixed tick count, `None` following the bar's length (silx
    /// `_TickBar.setTicksNumber`).
    pub ticks_number: Option<usize>,
}

impl Default for ColorBarSettings {
    fn default() -> Self {
        Self {
            legend: String::new(),
            min_max_visible: true,
            ticks_number: None,
        }
    }
}

/// Whether an axis' limits are a change to tell listeners of (silx
/// `sigLimitsChanged`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AxisSignal {
    /// Counts the limit writes that were signalled.
    pub(crate) revision: u64,
    /// Where the aspect lock last left the axis while another one was set,
    /// which silx signals for the set axis only (items/axis.py:123-142).
    pub(crate) unsignalled: Option<(f64, f64)>,
}

/// One plot.
#[derive(Clone)]
pub struct Plot {
    /// Instance identifier.
    pub id: PlotId,
    /// Device pixels per logical point of the widget that last showed the plot,
    /// which a snapshot keeps.
    pub(crate) pixels_per_point: f32,
    /// [`dots_per_inch`](crate::core::items::dots_per_inch) of the widget that
    /// last showed the plot, which a snapshot and a pick between frames keep.
    pub(crate) dots_per_inch: f32,
    /// Data-area background color (maps to silx `setBackgroundColors`' data background).
    pub data_background: Color32,
    /// Colour and style handed to curves added without them.
    pub curve_cycle: CurveColorCycle,
    /// Chrome background color — the surround behind the gutters, axes and
    /// labels (silx `setBackgroundColors`' first colour). Defaults to white,
    /// whatever the host theme.
    pub background: Color32,
    /// Data-space limits `(x_min, x_max, y_min, y_max)`.
    pub limits: (f64, f64, f64, f64),
    /// silx `setAxesMargins`: the one rule sizing the data area inside the plot
    /// rect. Defaults to silx's (0.15, 0.1, 0.1, 0.15).
    pub margins: Margins,
    /// Colormap drawn as the colorbar (mirrors the displayed image's colormap).
    /// `None` hides the colorbar (`doc/design.md` §5·§8).
    pub colormap: Option<Colormap>,
    /// The colorbar follows the plot's items but has no colormap to show (an
    /// RGB(A) active image, or the active image removed): draw silx's empty bar
    /// (a disabled outline) instead of hiding the gutter. Meaningful only while
    /// [`colormap`](Self::colormap) is `None`.
    pub colorbar_empty: bool,
    /// Whether the built-in colorbar is drawn when a [`colormap`](Self::colormap)
    /// is present. Defaults to `true`. Composite views that render their own
    /// dedicated colorbar (e.g. `ImageView`, whose internal image plot still
    /// carries the active image's colormap) set this `false` so the colorbar is
    /// not drawn twice.
    pub show_colorbar: bool,
    /// What a caller sets on the static side colorbar.
    pub colorbar_settings: ColorBarSettings,
    /// Fill behind the static side colorbar's column, `None` leaving the
    /// host's background (silx `ScatterView` paints it white).
    pub colorbar_background: Option<Color32>,
    /// When `true` (and a [`colormap`](Self::colormap) is shown), the colorbar is
    /// the interactive pyqtgraph-style histogram colorbar (drag the handles to set
    /// the colormap's `vmin`/`vmax`) instead of a static strip. Defaults to
    /// `false`. The drag is surfaced via `PlotResponse::colorbar_dragged_levels`
    /// for the caller to apply (the colormap and any GPU image re-upload are the
    /// caller's, mirroring the marker/ROI single-owner pattern).
    pub colorbar_interactive: bool,
    /// `(counts, edges)` value-distribution histogram drawn beside the gradient
    /// when the colorbar is interactive (see
    /// [`crate::core::histogram::compute_histogram`]); `None` draws just the
    /// gradient + handles.
    pub colorbar_histogram: Option<(Vec<u64>, Vec<f64>)>,
    /// The image value range `(min, max)` the interactive colorbar's axis spans
    /// (handles move within it). `None` falls back to the colormap's
    /// `vmin`/`vmax`.
    pub colorbar_value_range: Option<(f64, f64)>,
    /// Armed by a view reset (Reset Zoom / Zoom Back / reset-to-data) so residual
    /// pointer-scroll *momentum* cannot immediately re-zoom and undo the reset.
    /// The pointer sits over the data area during a right-click "Reset Zoom", and
    /// macOS trackpad/Magic-Mouse momentum keeps `smooth_scroll_delta` non-zero
    /// for ~1 s after the gesture — so without this the wheel-zoom handler re-zooms
    /// on the frames right after the menu closes. Cleared once the scroll input
    /// settles back to zero, so a fresh scroll gesture zooms normally again.
    pub(crate) reset_scroll_guard: bool,
    /// Whether the mouse wheel / trackpad scroll zooms the view. `true` is the
    /// default. Set `false` to disable wheel zoom entirely for this plot (box-drag
    /// zoom, the toolbar Home/Zoom buttons, and the context menu still work); the
    /// whole wheel handler — including the momentum settle guard — is then skipped.
    pub scroll_zoom: bool,
    /// X-axis scale (linear, log10 or asinh) (`doc/design.md` §13 A3).
    /// Private: [`Plot::set_x_scale`] is the one write, so a switch to log
    /// cannot skip the refit.
    x_scale: Scale,
    /// Y-axis scale (linear, log10 or asinh); see [`Plot::set_y_scale`].
    y_scale: Scale,
    /// Reverse the X-axis on-screen direction (`doc/design.md` §13 A2).
    pub x_inverted: bool,
    /// Reverse the Y-axis on-screen direction.
    pub y_inverted: bool,
    /// Keep data square on screen (silx `setKeepDataAspectRatio`). Only a
    /// request: read [`Plot::keeps_data_aspect`], which also needs both axes
    /// linear. While it holds, [`Plot::fit_aspect`] keeps `limits` equal to
    /// the displayed range.
    pub keep_aspect: bool,
    /// The data area the aspect fit last used; lets limit writers inside
    /// `Plot` refit without being handed the area.
    aspect_area: Option<Rect>,
    /// The area whose change is a resize; see [`Plot::fit_aspect_in`].
    aspect_frame: Option<Rect>,
    /// The dimension the last limits write kept; see [`Plot::fit_aspect`].
    aspect_keep: Option<KeepDim>,
    /// The signalling state of X, Y and y2.
    pub(crate) signals: [AxisSignal; 3],
    /// Right Y axis limits `(y2_min, y2_max)`. They always exist, starting at
    /// 0..100 (silx `PlotWidget.__init__`); whether the axis is drawn is
    /// [`Self::has_right_axis`]. Curves bound to [`crate::YAxis::Right`] are
    /// plotted against it.
    pub y2: (f64, f64),
    /// Whether the right axis is drawn; see [`Self::has_right_axis`].
    right_axis: bool,
    /// Additional stacked Y axes beyond the built-in left/right pair (silx-style
    /// multi-axis). `extra[i]` backs [`crate::YAxis::Extra(i)`](crate::YAxis::Extra);
    /// curves bound there plot against its range/scale and its ticks/label are
    /// drawn stacked outward in its [`AxisSide`] gutter. Empty by default.
    pub extra: Vec<ExtraAxis>,
    /// Draw a crosshair + coordinate readout following the pointer when it is
    /// over the data area (silx `setGraphCursor`, `doc/design.md` §13 C1).
    pub crosshair: bool,
    /// Also draw the cursor's data coordinates in a box beside the crosshair.
    /// Off by default: silx draws only the two lines.
    pub crosshair_readout: bool,
    /// Colour, width and style of the crosshair lines.
    pub crosshair_style: GraphCursor,
    /// Colour of the box-zoom rubber band (silx `setInteractiveMode("zoom",
    /// color=)`, default unset: [`Self::data_foreground`], silx's black on its
    /// white plot); `None` draws no selection area.
    pub zoom_color: Option<crate::core::color::ItemColor>,
    /// Thin large monotonic-x curves to a per-column min/max envelope before
    /// drawing. Off by default: silx draws every vertex, and the envelope
    /// leaves a dense curve's interior sparse.
    pub decimate_curves: bool,
    /// Regions of interest drawn over the data area with draggable edge
    /// handles, each carrying its own appearance (color, name, selection,
    /// line width/style, fill — silx `RegionOfInterest`). Dragging an edge
    /// updates that ROI's geometry in place and the widget reports the changed
    /// index (`doc/design.md` §13 C3).
    pub rois: StackList<ManagedRoi>,
    /// Colour stamped onto an ROI without its own when it is added (silx
    /// `RegionOfInterestManager.getColor`/`setColor`, default red). Changing
    /// it does not recolour ROIs already added.
    pub roi_color: Color32,
    /// Which silx backend the plot's overlay items are drawn as.
    pub(crate) look: BackendLook,
    /// Index of the current/highlighted ROI, or `None` (silx
    /// `RegionOfInterestManager.getCurrentRoi`). Private so
    /// [`Self::set_current_roi`] is the sole writer of each ROI's `selected`
    /// flag, keeping "exactly the current ROI is highlighted" true by
    /// construction.
    current_roi: Option<usize>,
    /// The ROI being drawn was removed, so the draw that built it must start
    /// over (silx `removeRoi` → `_restart`; `clear` does not).
    restart_roi_draw: bool,
    /// Point / line markers drawn over the data area (silx `addMarker`). Each is
    /// a static overlay; the widget draws the list every frame.
    pub markers: StackList<Marker>,
    /// Backend item handles parallel to [`Self::markers`]: `marker_handles[i]` is
    /// the [`ItemHandle`] of `markers[i]`. Both vectors are rebuilt together by
    /// the backend's `sync_plot_items` (same length and order), so a marker drag
    /// can map the dragged mirror index back to the owning backend item for
    /// persistence. Empty until the first sync.
    ///
    /// INVARIANT: `marker_handles.len() == markers.len()` and
    /// `marker_handles[i]` identifies `markers[i]`.
    pub marker_handles: Vec<ItemHandle>,
    /// Polygon / rectangle / polyline / line shapes drawn over the data area
    /// (silx `addShape`). Static overlays drawn every frame.
    pub shapes: StackList<Shape>,
    /// Per-vertex-colored filled triangle meshes drawn in the data layer (silx
    /// `addTriangles`). Drawn every frame under the chrome.
    pub triangles: Vec<Triangles>,
    /// Stacking keys parallel to [`Self::triangles`] (missing entries stack as
    /// z 0 below everything stamped).
    pub(crate) triangle_stack: Vec<DrawSeq>,
    /// Stacking keys of the backend's GPU items (images and curves) in GPU draw
    /// order, so [`Self::base_draw_list`] can interleave them with shapes.
    /// Empty when no backend manages the GPU items.
    pub(crate) gpu_stack: Vec<DrawSeq>,
    /// Graph title, drawn centered above the data area (silx `setGraphTitle`,
    /// `BackendBase.setGraphTitle`). `None` reserves no top space for it.
    pub title: Option<String>,
    /// X-axis label, drawn centered below the X tick labels (silx
    /// `setGraphXLabel`). `None` reserves no extra bottom space.
    pub x_label: Option<String>,
    /// Left Y-axis label, drawn rotated at the far left (silx `setGraphYLabel`).
    /// `None` reserves no extra left space.
    pub y_label: Option<String>,
    /// Right (y2) Y-axis label, drawn rotated at the far right; only shown when
    /// the right axis is drawn ([`Self::has_right_axis`]). `None` reserves no extra right space.
    pub y2_label: Option<String>,
    /// Active curve's X label, overriding [`Self::x_label`] while that curve is
    /// active (silx `Axis._currentLabel`, set by `_setActiveItem` from the active
    /// curve's `getXLabel`). The high-level widget repopulates this each frame
    /// from the active curve; `None` falls back to the default. See
    /// [`Self::displayed_x_label`].
    pub active_x_label: Option<String>,
    /// Active curve's left-Y label, overriding [`Self::y_label`] (silx
    /// `Axis._currentLabel`). Set only when the active curve is bound to the left
    /// Y axis. See [`Self::active_x_label`].
    pub active_y_label: Option<String>,
    /// Active curve's right (y2) label, overriding [`Self::y2_label`] (silx
    /// `Axis._currentLabel`). Set only when the active curve is bound to the right
    /// Y axis. See [`Self::active_x_label`].
    pub active_y2_label: Option<String>,
    /// Foreground color of axes/frame/ticks/labels (silx `setForegroundColor`).
    /// Defaults to black, whatever the host theme.
    pub foreground: Color32,
    /// Grid-line color (silx `setGridColor`); defaults to silx's grey 0.7.
    /// `None` follows the foreground color.
    pub grid_color: Option<Color32>,
    /// Grid lines drawn in the data area (`setGraphGrid`).
    pub grid: GraphGrid,
    /// Pan/zoom constraints for the X axis (silx `getXAxis().setRangeConstraints`).
    pub x_constraints: AxisConstraints,
    /// Pan/zoom constraints for the left Y axis (silx `getYAxis().setRangeConstraints`).
    pub y_constraints: AxisConstraints,
    /// Maximum number of major ticks on the X axis.  `None` adapts the count to
    /// the axis pixel size (silx `niceNumbersAdaptative`).  The chrome calls
    /// `nice_ticks` with this value, so the actual count may be slightly lower to
    /// keep round step sizes.
    pub x_max_ticks: Option<usize>,
    /// Maximum number of major ticks on the left Y axis.  `None` adapts the count
    /// to the axis pixel size (silx `niceNumbersAdaptative`).
    pub y_max_ticks: Option<usize>,
    /// Limits-history stack mirroring silx `LimitsHistory`. Each entry is a
    /// full view snapshot `(x_min, x_max, y_min, y_max, y2)`. The widget pushes
    /// before a zoom/box-zoom/pan; [`Self::zoom_back`] restores the most recent
    /// entry. Like silx, the stack is unbounded (silx `LimitsHistory` is a plain
    /// list with no depth cap).
    limits_history: Vec<LimitsHistoryEntry>,
    /// Whether the X axis refits to data on reset-zoom (silx
    /// `Axis.setAutoScale` / `PlotWidget.setXAxisAutoScale`). Defaults to `true`.
    x_autoscale: bool,
    /// Whether the left Y axis refits to data on reset-zoom
    /// (`setYAxisAutoScale`). Defaults to `true`.
    y_autoscale: bool,
    /// Whether the right (y2) Y axis refits to data on reset-zoom. Defaults to
    /// `true`. silx ties y2 autoscale to the left Y axis flag; here it is
    /// tracked separately so a caller can pin only the y2 range.
    y2_autoscale: bool,
    /// Cached per-axis data bounds, mirroring silx `PlotWidget._dataRange`
    /// (returned by `getDataRange`). The high-level widget owns item data and
    /// pushes the accumulated bounds here via
    /// [`Self::set_scaled_data_ranges`], one per pair of log scales and indexed
    /// as there; the model layer holds no items, so this is `None` until
    /// populated.
    data_ranges: Option<[DataRange; 4]>,
    /// Per-side data margins applied around the visible data on reset-zoom
    /// (silx `setDataMargins`). Zero by default.
    data_margins: DataMargins,
    /// Whether the axes (frame, ticks, labels) are displayed (silx
    /// `setAxesDisplayed` / `isAxesDisplayed`). Defaults to `true`. Wired: when
    /// `false` the widget passes `axes_hidden` to `chrome::layout`, which
    /// collapses the axis gutters to zero so the data area fills the rect
    /// (silx `setAxesDisplayed(False)` -> `setAxesMargins(0,0,0,0)`).
    axes_displayed: bool,
    /// Redraw-dirty state (silx `_dirty`). Defaults to [`DirtyState::Clean`].
    dirty: DirtyState,
    /// Whether the plot is redrawn automatically on change (silx `_autoreplot`).
    /// Defaults to `true`, matching silx after `_init`.
    autoreplot: bool,
    /// X-axis tick mode (silx `getXAxis().getTickMode`). Defaults to
    /// [`TickMode::Numeric`] (zero behavior change). When [`TickMode::TimeSeries`]
    /// the chrome formats the X tick labels as date-times. silx supports the
    /// time-series mode on the X axis only (see [`TickMode`]), so there is no
    /// Y-axis counterpart.
    x_tick_mode: TickMode,
    /// X-axis time zone used to lay out date-time ticks when
    /// [`TickMode::TimeSeries`] is active (silx `getXAxis().setTimeZone`).
    /// Defaults to the local zone, UTC if it cannot be read: silx's default
    /// `None` means local time (`items/axis.py:248`, `_PlotAxis.py:50,482`).
    x_time_zone: TimeZone,
    /// Epoch offset added to X tick *values* before they are formatted as
    /// date-times under [`TickMode::TimeSeries`] (rsplot extension, no silx
    /// counterpart). The stored X data values are interpreted as
    /// `epoch - x_time_offset`, so a caller can upload small relative
    /// coordinates — an `f32`-safe GPU vertex range — while the time ticks still
    /// read absolute wall-clock. The curve vertex path packs positions as `f32`
    /// (`render/gpu_curve.rs::pack`), so an absolute epoch (~1.7e9) would lose
    /// ~128 s of precision and a few-second strip-chart window could not render.
    /// Defaults to `0.0` (the X values *are* epoch seconds, so TimeSeries labels
    /// are unchanged from the offset-free behavior).
    x_time_offset: f64,
    /// Infinite line items drawn over the data area (silx `Line`,
    /// `items/shape.py:289`). Each is clipped to the current viewport and drawn
    /// every frame.
    lines: StackList<Line>,
    /// Next insertion-order stamp ([`Self::next_draw_seq`]).
    next_seq: u64,
    /// Whether the arrow keys pan the data area when the plot is focused (silx
    /// `setPanWithArrowKeys` / `isPanWithArrowKeys`). Defaults to `true`,
    /// matching silx `PlotWidget._panWithArrowKeys = True`. When `false` the
    /// widget ignores arrow-key presses (silx gates the same handler on
    /// `if self._panWithArrowKeys` in `PlotWidget._handleArrowKey`).
    pan_with_arrow_keys: bool,
    /// Which axes a box or wheel zoom changes (silx
    /// `PlotInteraction.getZoomEnabledAxes`). A disabled axis keeps its range
    /// (silx `Zoom._getAxesExtent` substitutes the full plot bounds).
    zoom_enabled_axes: EnabledAxes,
}

/// Which axes a zoom changes (silx `_utils.panzoom.EnabledAxes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnabledAxes {
    /// X axis.
    pub x: bool,
    /// Left Y axis.
    pub y: bool,
    /// Right Y axis.
    pub y2: bool,
}

impl EnabledAxes {
    pub const fn new(x: bool, y: bool, y2: bool) -> Self {
        Self { x, y, y2 }
    }

    /// True only if every axis is disabled (silx `EnabledAxes.isDisabled`).
    pub const fn is_disabled(self) -> bool {
        !(self.x || self.y || self.y2)
    }
}

impl Default for EnabledAxes {
    fn default() -> Self {
        Self::new(true, true, true)
    }
}

/// One snapshot in [`Plot::limits_history`]: the left-axes limits plus the
/// optional right (y2) axis range, mirroring silx `LimitsHistory`'s
/// `(xmin, xmax, ymin, ymax, y2min, y2max)` tuple.
type LimitsHistoryEntry = ((f64, f64, f64, f64), (f64, f64));

/// One entry of the base layer's back-to-front list
/// ([`Plot::base_draw_list`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BaseEntry {
    /// Position in the backend's GPU draw order (an image or a curve).
    Gpu(usize),
    Triangles(usize),
    Shape(usize),
    Line(usize),
}

/// A list of stacked overlay items (shapes, markers, ROIs, lines). Reads like a
/// slice and keeps `remove` / `retain` / `clear`, but has no public `push` or
/// `insert`: items enter only through `Plot::add_*`, which stamp their
/// insertion order.
#[derive(Clone, Debug, PartialEq)]
pub struct StackList<T>(Vec<T>);

impl<T> StackList<T> {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, item: T) {
        self.0.push(item);
    }

    fn insert(&mut self, index: usize, item: T) {
        self.0.insert(index, item);
    }

    /// Remove and return the item at `index`, shifting later items down.
    pub fn remove(&mut self, index: usize) -> T {
        self.0.remove(index)
    }

    /// Keep only the items for which `keep` returns `true`.
    pub fn retain(&mut self, keep: impl FnMut(&T) -> bool) {
        self.0.retain(keep);
    }

    /// Remove every item.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl<T> Default for StackList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::ops::Deref for StackList<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> std::ops::DerefMut for StackList<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl Plot {
    /// Create a plot with the given id, silx's white data background, silx's 0..100 limits,
    /// no margins, and no colorbar.
    pub fn new(id: PlotId) -> Self {
        Self {
            id,
            pixels_per_point: 1.0,
            dots_per_inch: crate::core::items::DEFAULT_DOTS_PER_INCH,
            data_background: Color32::WHITE,
            curve_cycle: CurveColorCycle::default(),
            background: Color32::WHITE,
            limits: (0.0, 100.0, 0.0, 100.0),
            margins: Margins::default(),
            colormap: None,
            colorbar_empty: false,
            show_colorbar: true,
            colorbar_interactive: false,
            colorbar_settings: ColorBarSettings::default(),
            colorbar_background: None,
            colorbar_histogram: None,
            colorbar_value_range: None,
            reset_scroll_guard: false,
            scroll_zoom: true,
            x_scale: Scale::Linear,
            y_scale: Scale::Linear,
            x_inverted: false,
            y_inverted: false,
            keep_aspect: false,
            aspect_area: None,
            aspect_frame: None,
            aspect_keep: None,
            signals: Default::default(),
            y2: (0.0, 100.0),
            right_axis: false,
            extra: Vec::new(),
            crosshair: false,
            crosshair_readout: false,
            crosshair_style: GraphCursor::default(),
            zoom_color: Some(crate::core::color::ItemColor::UNSET),
            decimate_curves: false,
            rois: StackList::new(),
            roi_color: DEFAULT_ROI_COLOR,
            look: BackendLook::default(),
            current_roi: None,
            restart_roi_draw: false,
            markers: StackList::new(),
            marker_handles: Vec::new(),
            shapes: StackList::new(),
            triangles: Vec::new(),
            title: None,
            x_label: None,
            y_label: None,
            y2_label: None,
            active_x_label: None,
            active_y_label: None,
            active_y2_label: None,
            foreground: Color32::BLACK,
            grid_color: Some(Color32::from_gray(179)),
            grid: GraphGrid::None,
            x_constraints: AxisConstraints::default(),
            y_constraints: AxisConstraints::default(),
            x_max_ticks: None,
            y_max_ticks: None,
            limits_history: Vec::new(),
            x_autoscale: true,
            y_autoscale: true,
            y2_autoscale: true,
            data_ranges: None,
            data_margins: DataMargins::default(),
            axes_displayed: true,
            dirty: DirtyState::Clean,
            autoreplot: true,
            x_tick_mode: TickMode::Numeric,
            x_time_zone: TimeZone::local().unwrap_or(TimeZone::Utc),
            x_time_offset: 0.0,
            lines: StackList::new(),
            next_seq: 0,
            triangle_stack: Vec::new(),
            gpu_stack: Vec::new(),
            pan_with_arrow_keys: true,
            zoom_enabled_axes: EnabledAxes::default(),
        }
    }

    /// The colour an unset [`ItemColor`](crate::core::color::ItemColor) draws
    /// in on the data area: silx's black on a light data background; on a dark
    /// one the foreground, or white when the foreground is dark too.
    pub fn data_foreground(&self) -> Color32 {
        use crate::core::color::is_dark;
        if !is_dark(self.data_background) {
            Color32::BLACK
        } else if is_dark(self.foreground) {
            Color32::WHITE
        } else {
            self.foreground
        }
    }

    /// The index of the current/highlighted ROI, or `None` (silx
    /// `RegionOfInterestManager.getCurrentRoi`).
    pub fn current_roi(&self) -> Option<usize> {
        self.current_roi
    }

    /// Set the current ROI by index, or `None` to clear it (silx
    /// `RegionOfInterestManager.setCurrentRoi`): the previous current ROI loses
    /// its highlight and the new one gains it. An out-of-range index clears the
    /// selection. This is the sole writer of every ROI's `selected` flag, so the
    /// invariant "exactly the current ROI is highlighted" holds by construction.
    pub fn set_current_roi(&mut self, index: Option<usize>) {
        self.current_roi = match index {
            Some(i) if i < self.rois.len() => Some(self.focus_target(i)),
            _ => None,
        };
        self.sync_roi_selection();
    }

    /// The ROI selected when `index` is: the end of its focus-proxy chain (silx
    /// `setCurrentRoi`). Terminates because `set_roi_focus_proxy` keeps the
    /// chains acyclic.
    fn focus_target(&self, mut index: usize) -> usize {
        while let Some(next) = self.rois[index].focus_proxy {
            index = next;
        }
        index
    }

    /// Make `proxy` the ROI selected in place of the one at `index` (silx
    /// `setFocusProxy`), or clear it with `None`. Rejected (`false`, nothing
    /// changed) for an out-of-range index, or a proxy that is out of range or
    /// would close a cycle; silx instead raises when selection follows a chain
    /// deeper than 10.
    pub fn set_roi_focus_proxy(&mut self, index: usize, proxy: Option<usize>) -> bool {
        if index >= self.rois.len() {
            return false;
        }
        if let Some(mut p) = proxy {
            if p >= self.rois.len() {
                return false;
            }
            loop {
                if p == index {
                    return false;
                }
                match self.rois[p].focus_proxy {
                    Some(next) => p = next,
                    None => break,
                }
            }
        }
        self.rois[index].focus_proxy = proxy;
        true
    }

    /// Mirror [`Self::current_roi`] onto each ROI's `selected` flag so exactly
    /// the current ROI is highlighted (silx highlights only the current ROI).
    fn sync_roi_selection(&mut self) {
        let current = self.current_roi;
        for (i, r) in self.rois.iter_mut().enumerate() {
            r.selected = Some(i) == current;
        }
    }

    /// Remove the ROI at `index`, adjusting [`Self::current_roi`] so it keeps
    /// pointing at the same ROI (or clears when the current one is removed),
    /// then re-syncing the `selected` flags (silx
    /// `RegionOfInterestManager.removeRoi`) and returns what was removed. An
    /// out-of-range index is ignored.
    /// This is the sole removal path, so the current-ROI invariant holds across
    /// every removal (no caller pokes `rois`/`current_roi` directly).
    pub fn remove_roi(&mut self, index: usize) -> Option<RoiRemoval> {
        if index >= self.rois.len() {
            return None;
        }
        let was_current = self.current_roi == Some(index);
        let roi = self.rois.remove(index);
        self.restart_roi_draw |= roi.is_being_created();
        // A proxy whose target is gone is dropped (silx weakref); later targets
        // shift down.
        for r in self.rois.iter_mut() {
            r.focus_proxy = match r.focus_proxy {
                Some(p) if p == index => None,
                Some(p) if p > index => Some(p - 1),
                other => other,
            };
        }
        self.current_roi = match self.current_roi {
            Some(c) if c == index => None,
            Some(c) if c > index => Some(c - 1),
            other => other,
        };
        self.sync_roi_selection();
        Some(RoiRemoval {
            index,
            was_current,
            roi,
        })
    }

    /// End the ROI draw in progress, removing its ROI (silx
    /// `__roiInteractiveModeEnded`).
    pub fn end_roi_draw(&mut self) -> Option<RoiRemoval> {
        self.drawn_roi().and_then(|index| self.remove_roi(index))
    }

    /// Index of the ROI the user is drawing (silx `_drawnROI`), if any.
    #[must_use]
    pub fn drawn_roi(&self) -> Option<usize> {
        self.rois.iter().position(ManagedRoi::is_being_created)
    }

    /// Where the ROI stamped `order` now sits, if it is still in the plot.
    pub(crate) fn roi_index(&self, order: u64) -> Option<usize> {
        self.rois.iter().position(|r| r.seq.order() == order)
    }

    /// Whether the ROI draw must start over, clearing the request.
    pub(crate) fn take_roi_draw_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart_roi_draw)
    }

    /// Remove every ROI and clear the current selection (silx
    /// `RegionOfInterestManager.clear`). Resetting `current_roi` to `None` keeps
    /// the invariant: no current index dangles past the emptied collection.
    pub fn clear_rois(&mut self) {
        self.rois.clear();
        self.current_roi = None;
    }

    /// Whether the right Y axis is drawn (silx `BackendOpenGL`
    /// `_plotFrame.isY2Axis`). The backend sets it only when a curve on the
    /// right axis is drawn or undrawn, to whether an item, hidden or not,
    /// curve or marker, is then on the right axis. So it stays on after the
    /// only right curve is hidden, and adding or removing a marker leaves it
    /// as it is. The one rule for the right axis' ticks, label, gutter and
    /// transform.
    pub fn has_right_axis(&self) -> bool {
        self.right_axis
    }

    /// Set [`Self::has_right_axis`]. The backend sets it when a right curve is
    /// drawn or undrawn ([`crate::WgpuBackend::remove_hosted`] for a host that
    /// keeps its own items); a caller that uploads curves without a backend
    /// sets it itself.
    pub fn set_right_axis(&mut self, on: bool) {
        self.right_axis = on;
    }

    /// Append the current view (left limits plus the y2 range) to the limits
    /// history, mirroring silx `LimitsHistory.push`. The widget calls this
    /// before applying a zoom/box-zoom/pan so [`Self::zoom_back`] can restore it.
    pub fn push_limits(&mut self) {
        self.limits_history.push((self.limits, self.y2));
    }

    /// Restore the most recently pushed view, mirroring silx
    /// `LimitsHistory.pop`. Returns `true` if a stored view was restored, or
    /// `false` if the history was empty (silx falls back to `resetZoom`; here
    /// the caller decides, and `false` signals that nothing was restored).
    pub fn zoom_back(&mut self) -> bool {
        if let Some((limits, y2)) = self.limits_history.pop() {
            self.set_limits(limits, y2);
            self.reset_scroll_guard = true;
            true
        } else {
            false
        }
    }

    /// Clear the stored limits history, mirroring silx `LimitsHistory.clear`
    /// (called on reset / zoom-mode change).
    pub fn clear_limits_history(&mut self) {
        self.limits_history.clear();
    }

    /// Number of stored history entries, mirroring `len(LimitsHistory)`.
    pub fn limits_history_len(&self) -> usize {
        self.limits_history.len()
    }

    /// Whether the X axis refits to data on reset-zoom (silx
    /// `isXAxisAutoScale`).
    pub fn x_autoscale(&self) -> bool {
        self.x_autoscale
    }

    /// Set whether the X axis refits to data on reset-zoom
    /// (silx `setXAxisAutoScale`).
    pub fn set_x_autoscale(&mut self, on: bool) {
        self.x_autoscale = on;
    }

    /// Whether the left Y axis refits to data on reset-zoom (silx
    /// `isYAxisAutoScale`).
    pub fn y_autoscale(&self) -> bool {
        self.y_autoscale
    }

    /// Set whether the left Y axis refits to data on reset-zoom
    /// (silx `setYAxisAutoScale`).
    pub fn set_y_autoscale(&mut self, on: bool) {
        self.y_autoscale = on;
    }

    /// Whether the right (y2) Y axis refits to data on reset-zoom.
    pub fn y2_autoscale(&self) -> bool {
        self.y2_autoscale
    }

    /// Set whether the right (y2) Y axis refits to data on reset-zoom.
    pub fn set_y2_autoscale(&mut self, on: bool) {
        self.y2_autoscale = on;
    }

    /// The cached per-axis data range under the current scales, mirroring silx
    /// `getDataRange`. Returns a [`DataRange`] with each member `None` until
    /// the high-level widget pushes bounds. silx lazily recomputes from items
    /// here; this model layer holds no items, so an unset range reads as all
    /// `None`.
    pub fn data_range(&self) -> DataRange {
        let log = |scale| usize::from(scale == Scale::Log10);
        let index = log(self.x_scale) | log(self.y_scale) << 1;
        self.data_ranges
            .map_or_else(DataRange::default, |ranges| ranges[index])
    }

    /// Store one data range for every scale.
    pub fn set_data_range(&mut self, range: DataRange) {
        self.data_ranges = Some([range; 4]);
    }

    /// Store the accumulated per-axis data bounds (silx populates `_dataRange`
    /// from its items in `_updateDataRange`) under each pair of log scales,
    /// `(x, y)` = linear/linear, log/linear, linear/log, log/log. The
    /// high-level widget owns the item data and calls this.
    pub fn set_scaled_data_ranges(&mut self, ranges: [DataRange; 4]) {
        self.data_ranges = Some(ranges);
    }

    /// The X-axis scale.
    pub fn x_scale(&self) -> Scale {
        self.x_scale
    }

    /// The Y-axis scale, shared by the left and right axes.
    pub fn y_scale(&self) -> Scale {
        self.y_scale
    }

    /// Set the X axis scale. A switch to log with a lower limit `<= 0` refits
    /// the axis to its positive data (silx `XAxis._internalSetScale`,
    /// items/axis.py:398-420).
    pub fn set_x_scale(&mut self, scale: Scale) {
        if self.x_scale == scale {
            return;
        }
        self.x_scale = scale;
        let (x0, x1, y0, y1) = self.limits;
        if scale == Scale::Log10 && x0 <= 0.0 {
            let (lo, hi) = self.log_refit(x1, |r| r.x);
            let x = clamp_axis_limits(lo, hi, true);
            self.set_axis_limits((x.0, x.1, y0, y1), self.y2, KeepDim::X);
        }
    }

    /// Set the left Y axis scale; the right axis shares it and keeps its
    /// limits (silx `YAxis._internalSetScale`, items/axis.py:463-482).
    pub fn set_y_scale(&mut self, scale: Scale) {
        if self.y_scale == scale {
            return;
        }
        self.y_scale = scale;
        let (x0, x1, y0, y1) = self.limits;
        if scale == Scale::Log10 && y0 <= 0.0 {
            let (lo, hi) = self.log_refit(y1, |r| r.y);
            let y = clamp_axis_limits(lo, hi, true);
            self.set_axis_limits((x0, x1, y.0, y.1), self.y2, KeepDim::Y);
        }
    }

    /// The range a log axis with upper limit `vmax` refits to, called with the
    /// new scale already set.
    fn log_refit(&self, vmax: f64, axis: fn(DataRange) -> Option<(f64, f64)>) -> (f64, f64) {
        let positive = axis(self.data_range()).filter(|&(lo, _)| lo > 0.0);
        match positive {
            None => (1.0, 100.0),
            Some((lo, _)) if vmax > 0.0 && lo < vmax => (lo, vmax),
            Some(range) => range,
        }
    }

    /// Refit the view from the cached [`Self::data_range`], honoring the per-axis
    /// autoscale flags (silx `PlotWidget.resetZoom` with `getDataRange()`).
    /// Equivalent to `reset_zoom_to_data_range(self.data_range())`.
    pub fn reset_zoom(&mut self) {
        self.reset_zoom_to_data_range(self.data_range());
        // Arm the scroll-momentum guard here, at the user-facing reset verb —
        // NOT inside `reset_zoom_to_data_range`. The widget funnels its
        // autoscale-refit-on-content-change through that low-level fn on every
        // add/clear/remove, so arming there made each rebuild swallow the next
        // wheel-zoom (the guard stayed armed as long as content kept changing).
        // The context menu's "Reset Zoom" / "Zoom Back" call these verbs over the
        // data area (where trackpad momentum lands), so the guard is armed exactly
        // at the momentum-vulnerable gestures and nowhere else.
        self.reset_scroll_guard = true;
    }

    /// The per-side data margins applied around the data on reset-zoom (silx
    /// `getDataMargins`).
    pub fn data_margins(&self) -> DataMargins {
        self.data_margins
    }

    /// Set the per-side data margins (silx `setDataMargins`). The ratios expand
    /// each refit axis around its data range on the next reset-zoom; for log
    /// axes they expand in log space.
    pub fn set_data_margins(&mut self, margins: DataMargins) {
        self.data_margins = margins;
    }

    /// Whether the axes (frame/ticks/labels) are displayed (silx
    /// `isAxesDisplayed`).
    pub fn axes_displayed(&self) -> bool {
        self.axes_displayed
    }

    /// Show or hide the axes (silx `setAxesDisplayed`). When hidden, the widget
    /// passes `axes_hidden` to `chrome::layout`, which drops the axis gutters to
    /// zero (silx `setAxesMargins(0,0,0,0)`). Marks the plot dirty
    /// (full redraw) when the value changes, mirroring silx
    /// `setAxesDisplayed`'s `_setDirtyPlot()`.
    pub fn set_axes_displayed(&mut self, displayed: bool) {
        if displayed != self.axes_displayed {
            self.axes_displayed = displayed;
            self.set_dirty(false);
        }
    }

    /// Whether the arrow keys pan the data area when the plot is focused (silx
    /// `isPanWithArrowKeys`).
    pub fn pan_with_arrow_keys(&self) -> bool {
        self.pan_with_arrow_keys
    }

    /// Enable or disable arrow-key panning (silx `setPanWithArrowKeys`). Unlike
    /// most setters this does not mark the plot dirty: it only changes how a
    /// future key press is handled, never the current frame (silx
    /// `setPanWithArrowKeys` sets the flag without `_setDirtyPlot`).
    pub fn set_pan_with_arrow_keys(&mut self, pan: bool) {
        self.pan_with_arrow_keys = pan;
    }

    /// The axes enabled for zoom (silx `PlotInteraction.getZoomEnabledAxes`).
    pub fn zoom_enabled_axes(&self) -> EnabledAxes {
        self.zoom_enabled_axes
    }

    /// Choose which axes a box zoom affects (silx
    /// `PlotInteraction.setZoomEnabledAxes`). A disabled axis keeps its current
    /// range when a box zoom is applied. Like silx's setter this is a plain
    /// flag set: it does not mark the plot dirty (it only changes how a future
    /// box zoom is applied, not the current frame).
    pub fn set_zoom_enabled_axes(&mut self, enabled: EnabledAxes) {
        self.zoom_enabled_axes = enabled;
    }

    /// The current redraw-dirty state (silx `_getDirtyPlot`).
    pub fn dirty(&self) -> DirtyState {
        self.dirty
    }

    /// Mark the plot as needing redraw (silx `_setDirtyPlot`). `overlay_only`
    /// requests an overlay-only redraw. The transition matches silx exactly:
    /// from [`DirtyState::Clean`] an overlay-only mark becomes
    /// [`DirtyState::Overlay`] and a full mark becomes [`DirtyState::Full`];
    /// from any already-dirty state the mark escalates to [`DirtyState::Full`]
    /// (an overlay-only mark cannot downgrade an already-pending full redraw).
    pub fn set_dirty(&mut self, overlay_only: bool) {
        self.dirty = if self.dirty == DirtyState::Clean && overlay_only {
            DirtyState::Overlay
        } else {
            DirtyState::Full
        };
    }

    /// Clear the dirty state to [`DirtyState::Clean`] (silx resets `_dirty` to
    /// `False` in `_paintContext` after drawing). Call after a redraw has been
    /// performed.
    pub fn replot(&mut self) {
        self.dirty = DirtyState::Clean;
    }

    /// Whether automatic replot is enabled (silx `getAutoReplot`).
    pub fn autoreplot(&self) -> bool {
        self.autoreplot
    }

    /// Enable or disable automatic replot (silx `setAutoReplot`). State only;
    /// the render loop that would honor this is at the widget layer (deferred).
    pub fn set_autoreplot(&mut self, autoreplot: bool) {
        self.autoreplot = autoreplot;
    }

    /// The X-axis tick mode (silx `getXAxis().getTickMode`).
    pub fn x_tick_mode(&self) -> TickMode {
        self.x_tick_mode
    }

    /// Set the X-axis tick mode (silx `getXAxis().setTickMode`). With
    /// [`TickMode::TimeSeries`] the chrome formats the X tick labels as
    /// date-times (the data values are epoch seconds, UTC).
    pub fn set_x_tick_mode(&mut self, mode: TickMode) {
        self.x_tick_mode = mode;
    }

    /// The X-axis time zone for date-time ticks (silx
    /// `getXAxis().getTimeZone`).
    pub fn x_time_zone(&self) -> TimeZone {
        self.x_time_zone
    }

    /// Set the X-axis time zone for date-time ticks (silx
    /// `getXAxis().setTimeZone`). Only affects layout while the X tick mode is
    /// [`TickMode::TimeSeries`]; the data values stay epoch seconds (UTC) and
    /// the ticks are laid out in this zone's wall-clock calendar.
    pub fn set_x_time_zone(&mut self, tz: TimeZone) {
        self.x_time_zone = tz;
    }

    /// The X-axis epoch offset applied to date-time tick labels (rsplot
    /// extension; see the `x_time_offset` field docs).
    pub fn x_time_offset(&self) -> f64 {
        self.x_time_offset
    }

    /// Set the epoch offset added to X tick values before [`TickMode::TimeSeries`]
    /// formatting, so a caller feeding relative (`f32`-safe) X coordinates still
    /// gets absolute wall-clock tick labels. The stored X values are interpreted
    /// as `epoch - offset`; `0.0` (the default) means the X values already are
    /// epoch seconds. No effect outside the TimeSeries tick mode.
    pub fn set_x_time_offset(&mut self, offset: f64) {
        self.x_time_offset = offset;
    }

    /// Append an infinite line item (silx `addItem` of a `Line`). The widget
    /// clips each line to the current viewport and draws it every frame.
    pub fn add_line(&mut self, mut line: Line) {
        line.seq = self.next_draw_seq();
        self.lines.push(line);
    }

    /// Append a polygon / rectangle / polyline shape (silx `addShape`),
    /// stacked above every item added before it.
    pub fn add_shape(&mut self, mut shape: Shape) {
        shape.seq = self.next_draw_seq();
        self.shapes.push(shape);
    }

    /// Append a marker (silx `addMarker`), stacked above every item added
    /// before it. Returns its index in [`Self::markers`].
    pub fn add_marker(&mut self, mut marker: Marker) -> usize {
        marker.seq = self.next_draw_seq();
        self.markers.push(marker);
        self.markers.len() - 1
    }

    /// Append a region of interest, stacked above every item added before it.
    /// Returns its index in [`Self::rois`]. The ROI takes the current
    /// [`Self::roi_color`] now (silx `addRoi` with `useManagerColor=True`), so a
    /// later change of the manager colour leaves it alone.
    pub fn add_roi(&mut self, roi: ManagedRoi) -> usize {
        self.insert_roi(self.rois.len(), roi, true)
    }

    /// [`Self::add_roi`] at position `index` (silx `addRoi(index=)`); an index
    /// past the end appends. The current ROI keeps pointing at the same ROI.
    /// `use_manager_color` overwrites the ROI's colour with [`Self::roi_color`]
    /// (silx `useManagerColor`); `false` keeps its own, taking the manager
    /// colour only when it has none. Returns the position the ROI took.
    pub fn insert_roi(
        &mut self,
        index: usize,
        mut roi: ManagedRoi,
        use_manager_color: bool,
    ) -> usize {
        let index = index.min(self.rois.len());
        roi.seq = self.next_draw_seq();
        if use_manager_color {
            roi.color = Some(self.roi_color);
        } else {
            roi.color.get_or_insert(self.roi_color);
        }
        roi.focus_proxy = None;
        // A drag held on the ROI ended when it left a plot.
        roi.release_handles();
        self.rois.insert(index, roi);
        for r in self.rois.iter_mut() {
            if let Some(p) = r.focus_proxy.as_mut()
                && *p >= index
            {
                *p += 1;
            }
        }
        if let Some(c) = self.current_roi.as_mut()
            && *c >= index
        {
            *c += 1;
        }
        index
    }

    /// The base layer's items back to front (silx `_renderItems(overlay=False)`):
    /// GPU items, triangles and non-overlay shapes and lines, ordered by z and
    /// then insertion order. Overlay items are drawn after the frame.
    pub(crate) fn base_draw_list(&self) -> Vec<BaseEntry> {
        let mut entries: Vec<(DrawSeq, BaseEntry)> = Vec::new();
        entries.extend(
            self.gpu_stack
                .iter()
                .enumerate()
                .map(|(i, k)| (*k, BaseEntry::Gpu(i))),
        );
        entries.extend((0..self.triangles.len()).map(|i| {
            let key = self.triangle_stack.get(i).copied().unwrap_or_default();
            (key, BaseEntry::Triangles(i))
        }));
        entries.extend(
            self.shapes
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.is_overlay)
                .map(|(i, s)| (s.seq, BaseEntry::Shape(i))),
        );
        entries.extend(
            self.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| !l.is_overlay)
                .map(|(i, l)| (l.seq, BaseEntry::Line(i))),
        );
        entries.sort_by(|a, b| a.0.cmp_stack(b.0));
        entries.into_iter().map(|(_, e)| e).collect()
    }

    /// The next insertion-order stamp. One counter serves every item kind, so
    /// shapes, lines, markers and ROIs interleave in the order they were added.
    pub(crate) fn next_draw_seq(&mut self) -> DrawSeq {
        let seq = DrawSeq::stamped(self.next_seq);
        self.next_seq += 1;
        seq
    }

    /// Replace the shape and marker lists with a backend mirror whose items
    /// were already stamped by [`Self::next_draw_seq`] when they were added.
    pub(crate) fn set_overlay_mirror(
        &mut self,
        shapes: Vec<Shape>,
        markers: Vec<Marker>,
        marker_handles: Vec<ItemHandle>,
    ) {
        debug_assert_eq!(markers.len(), marker_handles.len());
        self.shapes = StackList(shapes);
        self.markers = StackList(markers);
        self.marker_handles = marker_handles;
    }

    /// The infinite line items (silx `Line` items).
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Mutable access to the infinite line items.
    pub fn lines_mut(&mut self) -> &mut StackList<Line> {
        &mut self.lines
    }

    /// The X-axis label to display, given the active curve's X label (silx
    /// `Axis.getLabel`). The active curve's `active_label` overrides the default
    /// [`Self::x_label`] when set, otherwise the default shows, otherwise empty.
    /// See [`resolved_axis_label`].
    pub fn x_axis_label(&self, active_label: Option<&str>) -> String {
        resolved_axis_label(self.x_label.as_deref(), active_label)
    }

    /// The left-Y-axis label to display, given the active curve's Y label (silx
    /// `Axis.getLabel`). See [`Self::x_axis_label`].
    pub fn y_axis_label(&self, active_label: Option<&str>) -> String {
        resolved_axis_label(self.y_label.as_deref(), active_label)
    }

    /// The right (y2) axis label to display, given the active curve's y2 label
    /// (silx `Axis.getLabel`). See [`Self::x_axis_label`].
    pub fn y2_axis_label(&self, active_label: Option<&str>) -> String {
        resolved_axis_label(self.y2_label.as_deref(), active_label)
    }

    /// The X-axis label actually drawn this frame: the active curve's X label
    /// ([`Self::active_x_label`], set by the widget from the active curve)
    /// overriding the graph default [`Self::x_label`], or `None` when neither is
    /// set (silx `Axis._currentLabel`). `None` means nothing is drawn.
    pub fn displayed_x_label(&self) -> Option<String> {
        let label = self.x_axis_label(self.active_x_label.as_deref());
        (!label.is_empty()).then_some(label)
    }

    /// The left-Y-axis label actually drawn this frame (silx `Axis._currentLabel`).
    /// See [`Self::displayed_x_label`].
    pub fn displayed_y_label(&self) -> Option<String> {
        let label = self.y_axis_label(self.active_y_label.as_deref());
        (!label.is_empty()).then_some(label)
    }

    /// The right (y2) axis label actually drawn this frame (silx
    /// `Axis._currentLabel`). See [`Self::displayed_x_label`].
    pub fn displayed_y2_label(&self) -> Option<String> {
        let label = self.y2_axis_label(self.active_y2_label.as_deref());
        (!label.is_empty()).then_some(label)
    }

    /// The explicit grid-line color override (silx `getGridColor`). `None` means
    /// the grid follows the foreground color; see [`Self::effective_grid_color`].
    pub fn grid_color(&self) -> Option<Color32> {
        self.grid_color
    }

    /// Set (or clear, with `None`) the grid-line color override (silx
    /// `setGridColor`). Marks the plot dirty on change, mirroring silx's
    /// `_foregroundColorsUpdated` -> `_setDirtyPlot()`. Wired: the widget passes
    /// this through `chrome::Style::new(foreground, background, grid_color)`
    /// (`plot_widget.rs`), so the grid renders with this color independently of
    /// the foreground (axis/frame) color; see [`Self::effective_grid_color`].
    pub fn set_grid_color(&mut self, color: Option<Color32>) {
        if self.grid_color != color {
            self.grid_color = color;
            self.set_dirty(false);
        }
    }

    /// Resolve the color the grid lines should use given the resolved
    /// `foreground` color, mirroring silx `_foregroundColorsUpdated`: the
    /// explicit [`Self::grid_color`] when set, otherwise `foreground`.
    pub fn effective_grid_color(&self, foreground: Color32) -> Color32 {
        self.grid_color.unwrap_or(foreground)
    }

    /// Refit ALL axes to `data` regardless of the autoscale flags, mirroring
    /// silx `_forceResetZoom` (`PlotWidget.py:3308-3345`) including its
    /// cross-axis defaults (`:3326-3335`):
    /// - X with no data → `(1, 100)`;
    /// - left Y with no data → `(1, 100)`, unless right-axis data exists, in
    ///   which case the left axis adopts the right range;
    /// - y2 with no data → the left range.
    ///
    /// Every range then goes through `setLimits(margins=True)` semantics: the
    /// silx `checkAxisLimits` repair first, then the data margins
    /// (`PlotWidget.py:2705-2716`).
    pub fn force_reset_zoom_to_data_range(&mut self, data: DataRange) {
        self.force_reset_zoom_with_margins(data, self.data_margins);
    }

    /// [`Self::force_reset_zoom_to_data_range`] with explicit margins instead
    /// of the stored ones (silx `resetZoom(dataMargins=...)`).
    pub fn force_reset_zoom_with_margins(&mut self, data: DataRange, m: DataMargins) {
        // Cross-axis defaults (silx _forceResetZoom, PlotWidget.py:3326-3335).
        let (mut x_min, mut x_max) = data.x.unwrap_or((1.0, 100.0));
        let (mut y_min, mut y_max) = data.y.unwrap_or((1.0, 100.0));
        let (mut y2_min, mut y2_max) = match data.y2 {
            None => (y_min, y_max),
            Some((lo, hi)) => {
                if data.y.is_none() {
                    (y_min, y_max) = (lo, hi);
                }
                (lo, hi)
            }
        };

        let x_is_log = self.x_scale == Scale::Log10;
        let y_is_log = self.y_scale == Scale::Log10;

        // Repair through silx `checkAxisLimits` BEFORE margins: silx
        // `setLimits` runs per-axis `_checkLimits` as its first step
        // (PlotWidget.py:2705-2712 → _utils/panzoom.py:49-75). This is what
        // turns a single-point `(v, v)` data range into silx's ±10% window
        // instead of a degenerate span that NaNs the transform. The y2 axis
        // uses the left-Y log flag, as silx passes the left yAxis' scale for
        // the right axis throughout.
        (x_min, x_max) = clamp_axis_limits(x_min, x_max, x_is_log);
        (y_min, y_max) = clamp_axis_limits(y_min, y_max, y_is_log);
        (y2_min, y2_max) = clamp_axis_limits(y2_min, y2_max, y_is_log);

        // Then the data margins (setLimits margins=True; addMarginsToLimits
        // respects log axes, and y2 reuses the Y margin ratios).
        (x_min, x_max) = DataMargins::expand_axis(x_min, x_max, m.x_min, m.x_max, self.x_scale);
        (y_min, y_max) = DataMargins::expand_axis(y_min, y_max, m.y_min, m.y_max, self.y_scale);
        (y2_min, y2_max) = DataMargins::expand_axis(y2_min, y2_max, m.y_min, m.y_max, self.y_scale);

        self.set_limits((x_min, x_max, y_min, y_max), (y2_min, y2_max));
    }

    /// Display checked limits as silx `PlotWidget.setLimits` does, for the
    /// writes silx sends through it: set limits, reset zoom, zoom back,
    /// interactive zoom and pan, and a constraint change. The aspect lock first
    /// grows the request to the plot ratio, the constraints bind X and the left
    /// Y only (`_viewConstrains.normalize(*limits[:4])`, PlotWidget.py:2807),
    /// and the backend's aspect lock is applied last.
    pub(crate) fn set_limits(&mut self, mut limits: (f64, f64, f64, f64), y2: (f64, f64)) {
        if let Some(area) = self.aspect_area
            && self.keeps_data_aspect()
        {
            limits = expand_to_aspect(limits, area);
        }
        let (x_min, x_max, y_min, y_max) = limits;
        let (x_min, x_max) = self.x_constraints.apply(x_min, x_max);
        let (y_min, y_max) = self.y_constraints.apply(y_min, y_max);
        self.limits = (x_min, x_max, y_min, y_max);
        self.y2 = y2;
        self.refit_aspect_keeping(None);
        for signal in &mut self.signals {
            signal.revision += 1;
        }
    }

    /// Display checked limits of one axis, `keep`, as silx `Axis.setLimits`
    /// does: exactly what is given, with no view constraint, and `keep` left
    /// alone by the aspect lock. The other axis is passed as it is.
    pub(crate) fn set_axis_limits(
        &mut self,
        limits: (f64, f64, f64, f64),
        y2: (f64, f64),
        keep: KeepDim,
    ) {
        let old = self.axis_ranges();
        self.limits = limits;
        self.y2 = y2;
        let set = self.axis_ranges();
        self.refit_aspect_keeping(Some(keep));
        let kept = match keep {
            KeepDim::X => [true, false, false],
            KeepDim::Y => [false, true, true],
        };
        for (k, now) in self.axis_ranges().into_iter().enumerate() {
            if !kept[k] && now != set[k] {
                self.signals[k].unsignalled = Some(now);
            } else if set[k] != old[k] {
                self.signals[k].revision += 1;
            }
        }
    }

    /// The limits of X, Y and y2.
    fn axis_ranges(&self) -> [(f64, f64); 3] {
        let (x0, x1, y0, y1) = self.limits;
        [(x0, x1), (y0, y1), self.y2]
    }

    /// Which axes `reset_zoom` refits: `(x, y, y2)` autoscale flags, each
    /// forced on for a log axis whose lower limit is `<= 0` (silx
    /// `__getAxesLimitState`). The axes that are off keep their limits.
    pub(crate) fn reset_axes_auto(&self) -> (bool, bool, bool) {
        let (x_lo, _, y_lo, _) = self.limits;
        let x_auto = self.x_autoscale || (self.x_scale == Scale::Log10 && x_lo <= 0.0);
        let y_log_force = self.y_scale == Scale::Log10 && (y_lo <= 0.0 || self.y2.0 <= 0.0);
        (
            x_auto,
            self.y_autoscale || y_log_force,
            self.y2_autoscale || y_log_force,
        )
    }

    /// Refit the view to `data`, mirroring silx `PlotWidget.resetZoom`
    /// (`_resetZoom`): returns untouched when no axis is auto (silx "No reset
    /// required"), an axis being auto when its autoscale flag is on or, on a
    /// log scale, when its lower limit is `<= 0`, Y and y2 together when
    /// either's is (silx `__getAxesLimitState`); otherwise
    /// [`Self::force_reset_zoom_to_data_range`] with its cross-axis defaults
    /// and margins on every axis.
    ///
    /// `data` is the silx reset range: the caller already restricts it to the
    /// fixed axes' limits and gives a fixed axis its own limits, so a fixed
    /// axis comes back unchanged apart from the margins.
    ///
    /// This is the pure model operation; the high-level widget owns the actual
    /// `data` accumulation and calls this with the current
    /// range.
    pub fn reset_zoom_to_data_range(&mut self, data: DataRange) {
        self.reset_zoom_with_margins(data, self.data_margins);
    }

    /// [`Self::reset_zoom_to_data_range`] with explicit margins (silx
    /// `resetZoom(dataMargins=...)`).
    pub fn reset_zoom_with_margins(&mut self, data: DataRange, m: DataMargins) {
        let (x_auto, y_auto, y2_auto) = self.reset_axes_auto();
        if !(x_auto || y_auto || y2_auto) {
            return;
        }
        self.force_reset_zoom_with_margins(data, m);
        // NB: this low-level refit deliberately does NOT arm `reset_scroll_guard`.
        // It is the shared path for the widget's autoscale-refit-on-content-change
        // (every add/clear/remove), which is not a user gesture and must not
        // suppress the next wheel-zoom. The user-facing `reset_zoom` verb arms the
        // guard after calling this; `zoom_back` arms its own.
    }

    /// Whether the aspect lock is in effect: the flag, and both axes linear
    /// (silx `BackendOpenGL.isKeepDataAspectRatio`, any non-linear scale
    /// disables it). The `keep_aspect` field is only the request.
    pub fn keeps_data_aspect(&self) -> bool {
        self.keep_aspect && self.x_scale == Scale::Linear && self.y_scale == Scale::Linear
    }

    /// Make `limits` (and `y2`) the displayed range under keep-aspect for a
    /// plot whose data area is `area` (silx `_ensureAspectRatio`, called from
    /// `resizeGL`). This and [`Self::refit_aspect`] are the only writers of the
    /// aspect adjustment, so "while [`Self::keeps_data_aspect`] and the plot
    /// has a size, `limits` is what is displayed" holds: the widget calls
    /// [`Self::fit_aspect_in`] every frame, and every limits write inside the
    /// crate ends in `refit_aspect`.
    ///
    /// A resize re-derives the dimension from the data range (silx `resizeGL`
    /// → `_ensureAspectRatio(None)`); an unchanged area reuses the one the
    /// last write kept.
    pub fn fit_aspect(&mut self, area: Rect) {
        self.fit_aspect_in(area, area);
    }

    /// [`Self::fit_aspect`] for a data area set inside `frame`, the area silx's
    /// margins give: only a change of `frame` is a resize, so the gutters
    /// growing for their labels keep the dimension the last write kept.
    pub fn fit_aspect_in(&mut self, frame: Rect, area: Rect) {
        if self.aspect_frame != Some(frame) {
            self.aspect_keep = None;
        }
        self.aspect_frame = Some(frame);
        self.aspect_area = Some(area);
        let keep = self.aspect_keep;
        let ((limits, y2), keep) = self.aspect_fitted_with(area, keep);
        self.limits = limits;
        self.y2 = y2;
        self.aspect_keep = keep;
    }

    /// Fit after a limits write (silx `_setPlotBounds(keepDim)`): `keep` is the
    /// dimension the caller pins (`set_graph_x_limits` X, `set_graph_y_limits`
    /// Y); `None` picks it from the data range like `setLimits` and the
    /// keep-aspect toggle. Remembered for the frames until the next resize. A
    /// no-op before the first frame, as silx's `setLimits` is before the plot
    /// has a size.
    pub fn refit_aspect_keeping(&mut self, keep: Option<KeepDim>) {
        self.aspect_keep = keep;
        if let (Some(frame), Some(area)) = (self.aspect_frame, self.aspect_area) {
            self.fit_aspect_in(frame, area);
        }
    }

    /// [`Self::refit_aspect_keeping`] with the dimension picked from the data range.
    pub fn refit_aspect(&mut self) {
        self.refit_aspect_keeping(None);
    }

    /// The `(limits, y2)` [`Self::fit_aspect`] would store for `area`, without
    /// storing them: what an offscreen render of another size displays.
    pub fn aspect_fitted(&self, area: Rect) -> AspectFit {
        self.aspect_fitted_with(area, self.aspect_keep).0
    }

    fn aspect_fitted_with(
        &self,
        area: Rect,
        keep: Option<KeepDim>,
    ) -> (AspectFit, Option<KeepDim>) {
        if !self.keeps_data_aspect() {
            return ((self.limits, self.y2), keep);
        }
        let keep = keep.unwrap_or_else(|| {
            let data = self.data_range();
            find_dim_to_keep(area.width() as f64, area.height() as f64, data.x, data.y)
        });
        (
            ensure_aspect_ratio(self.limits, self.y2, area, keep),
            Some(keep),
        )
    }

    /// Build the data↔screen transform for the given data-area rect, honoring
    /// the per-axis scale and inversion. Under keep-aspect the caller has
    /// already run [`Self::fit_aspect`] for this `area`.
    pub fn transform(&self, area: Rect) -> Transform {
        self.transform_in(area, self.limits)
    }

    /// [`Self::transform`] as displayed at an `area` other than the one the
    /// plot was last fitted to (offscreen renders).
    pub fn transform_fitted(&self, area: Rect) -> Transform {
        self.transform_in(area, self.aspect_fitted(area).0)
    }

    /// [`Self::transform_y2`] for [`Self::transform_fitted`].
    pub fn transform_y2_fitted(&self, area: Rect) -> Transform {
        let (_, y2) = self.aspect_fitted(area);
        self.y2_in(self.transform_fitted(area), area, y2)
    }

    /// [`Self::transform_extra`] for [`Self::transform_fitted`].
    pub fn transform_extra_fitted(&self, index: usize, area: Rect) -> Option<Transform> {
        self.extra_in(self.transform_fitted(area), index, area)
    }

    fn transform_in(&self, area: Rect, limits: (f64, f64, f64, f64)) -> Transform {
        let (x_min, x_max, y_min, y_max) = limits;
        let x = Axis::displayed(x_min, x_max, self.x_scale, self.x_inverted);
        let y = Axis::displayed(y_min, y_max, self.y_scale, self.y_inverted);
        Transform::with_axes(x, y, area)
    }

    /// Build the transform for the secondary right (y2) axis, sharing the left
    /// transform's X axis exactly (including any aspect expansion) so curves on
    /// both axes stay aligned in X. The limits always exist, so this is
    /// defined whether or not the axis is drawn ([`Self::has_right_axis`]). The y2
    /// axis takes its scale and inversion from the left Y axis (silx
    /// `GLPlotFrame.isYAxisInverted`, `BackendOpenGL.setYAxisScale`).
    pub fn transform_y2(&self, area: Rect) -> Transform {
        self.y2_in(self.transform(area), area, self.y2)
    }

    fn y2_in(&self, left: Transform, area: Rect, (y2_min, y2_max): (f64, f64)) -> Transform {
        let y2 = Axis::displayed(y2_min, y2_max, self.y_scale, self.y_inverted);
        Transform::with_axes(left.x, y2, area)
    }

    /// Append an extra Y axis on `side` (range/label unset, linear, autoscaling)
    /// and return its index, usable as [`crate::YAxis::Extra(index)`](crate::YAxis::Extra).
    pub fn add_extra_axis(&mut self, side: AxisSide) -> usize {
        self.extra.push(ExtraAxis::new(side));
        self.extra.len() - 1
    }

    /// The extra axes in creation order (silx-style multi-axis).
    pub fn extra_axes(&self) -> &[ExtraAxis] {
        &self.extra
    }

    /// Shared read access to extra axis `index`, or `None` when unknown.
    pub fn extra_axis(&self, index: usize) -> Option<&ExtraAxis> {
        self.extra.get(index)
    }

    /// Mutable access to extra axis `index`, or `None` when unknown.
    pub fn extra_axis_mut(&mut self, index: usize) -> Option<&mut ExtraAxis> {
        self.extra.get_mut(index)
    }

    /// Build the transform for extra axis `index`, sharing the left transform's
    /// X axis exactly (including any aspect expansion) so curves on every axis
    /// stay aligned in X, and using the extra axis' own range and scale as Y.
    /// `None` when the index is unknown or the axis has no range yet (the caller
    /// then falls back to the left transform).
    pub fn transform_extra(&self, index: usize, area: Rect) -> Option<Transform> {
        self.extra_in(self.transform(area), index, area)
    }

    fn extra_in(&self, left: Transform, index: usize, area: Rect) -> Option<Transform> {
        let ax = self.extra.get(index)?;
        let (min, max) = ax.range?;
        let y = Axis::displayed(min, max, ax.scale, self.y_inverted);
        Some(Transform::with_axes(left.x, y, area))
    }

    /// Refit each autoscale-on extra axis to its data bounds, the multi-axis
    /// sibling of the left/right refit in [`Self::reset_zoom_to_data_range`].
    /// `data[i]` is extra axis `i`'s data bounds; a missing or `None` entry
    /// leaves that axis' range unchanged. Refit axes are expanded by the Y data
    /// margins (reusing the y2 margin/log rules), and a log axis whose lower
    /// bound is non-positive is force-refit so toggling it to log re-fits to
    /// positive data (matching the y2 branch of `reset_zoom_to_data_range`).
    pub fn reset_extra_axes_to(&mut self, data: &[Option<(f64, f64)>]) {
        let m = self.data_margins;
        for (i, ax) in self.extra.iter_mut().enumerate() {
            let is_log = ax.scale == Scale::Log10;
            let log_force = is_log && ax.range.map(|(lo, _)| lo <= 0.0).unwrap_or(true);
            if !(ax.autoscale || log_force) {
                continue;
            }
            if let Some(Some((lo, hi))) = data.get(i).copied() {
                // silx `checkAxisLimits` repair before margins, exactly like
                // the left/right refit (setLimits runs `_checkLimits` first,
                // PlotWidget.py:2705-2712): a single-point `(v, v)` range
                // becomes a ±10% window instead of a degenerate span.
                let (lo, hi) = clamp_axis_limits(lo, hi, is_log);
                ax.range = Some(DataMargins::expand_axis(lo, hi, m.y_min, m.y_max, ax.scale));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn area() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0))
    }

    #[test]
    fn data_foreground_contrasts_the_data_area() {
        let with = |data_background, foreground| {
            let mut p = Plot::new(0);
            p.data_background = data_background;
            p.foreground = foreground;
            p.data_foreground()
        };
        let grey = Color32::from_gray(200);
        // silx's black on a light data area, whatever the foreground.
        assert_eq!(with(Color32::WHITE, Color32::BLACK), Color32::BLACK);
        assert_eq!(with(Color32::WHITE, grey), Color32::BLACK);
        assert_eq!(with(Color32::WHITE, Color32::RED), Color32::BLACK);
        // On a dark one the foreground, or white past a dark foreground.
        assert_eq!(with(Color32::BLACK, grey), grey);
        assert_eq!(with(Color32::BLACK, Color32::BLACK), Color32::WHITE);
    }

    #[test]
    fn axis_constraints_unconstrained_is_passthrough() {
        let c = AxisConstraints::default();
        assert_eq!(c.apply(0.0, 10.0), (0.0, 10.0));
        assert!(c.is_unconstrained());
    }

    #[test]
    fn axis_constraints_leave_a_satisfying_range_bit_exact() {
        // silx `normalize` only edits a bound that violates a constraint; a
        // re-centred midpoint would turn (1.17e-38, 10) into (0, 10).
        let tiny = 1.1754943508222875e-38;
        assert_eq!(AxisConstraints::default().apply(tiny, 10.0), (tiny, 10.0));
        let c = AxisConstraints {
            min_pos: Some(-1.0e9),
            ..AxisConstraints::default()
        };
        assert_eq!(c.apply(tiny, 10.0), (tiny, 10.0));
    }

    #[test]
    fn axis_constraints_min_range_widens_span() {
        let c = AxisConstraints {
            min_range: Some(5.0),
            ..Default::default()
        };
        // Current span is 2.0, below min; should be widened to 5.0 centered on 1.0.
        let (lo, hi) = c.apply(0.0, 2.0);
        assert!((hi - lo - 5.0).abs() < 1e-10, "span={}", hi - lo);
        assert!(((lo + hi) / 2.0 - 1.0).abs() < 1e-10); // centered on original mid
    }

    #[test]
    fn axis_constraints_max_range_narrows_span() {
        let c = AxisConstraints {
            max_range: Some(5.0),
            ..Default::default()
        };
        // Current span is 10.0, above max; should be narrowed to 5.0 centered on 5.0.
        let (lo, hi) = c.apply(0.0, 10.0);
        assert!((hi - lo - 5.0).abs() < 1e-10, "span={}", hi - lo);
        assert!(((lo + hi) / 2.0 - 5.0).abs() < 1e-10);
    }

    #[test]
    fn axis_constraints_min_pos_shifts_window_right() {
        let c = AxisConstraints {
            min_pos: Some(2.0),
            ..Default::default()
        };
        // View [0, 4] would place lo below min_pos=2; shift right so lo=2.
        let (lo, hi) = c.apply(0.0, 4.0);
        assert!((lo - 2.0).abs() < 1e-10, "lo={lo}");
        assert!((hi - 6.0).abs() < 1e-10, "hi={hi}");
    }

    #[test]
    fn axis_constraints_max_pos_shifts_window_left() {
        let c = AxisConstraints {
            max_pos: Some(8.0),
            ..Default::default()
        };
        // View [6, 12] places hi above max_pos=8; shift left so hi=8.
        let (lo, hi) = c.apply(6.0, 12.0);
        assert!((hi - 8.0).abs() < 1e-10, "hi={hi}");
        assert!((lo - 2.0).abs() < 1e-10, "lo={lo}");
    }

    #[test]
    fn axis_constraints_view_wider_than_window_snaps_to_window() {
        let c = AxisConstraints {
            min_pos: Some(0.0),
            max_pos: Some(10.0),
            ..Default::default()
        };
        // View [-5, 15] (span 20) is wider than the [0, 10] window with both
        // ends out; silx normalize snaps it to exactly the window (span 10).
        let (lo, hi) = c.apply(-5.0, 15.0);
        assert!((lo - 0.0).abs() < 1e-10, "lo={lo}");
        assert!((hi - 10.0).abs() < 1e-10, "hi={hi}");
    }

    #[test]
    fn axis_constraints_max_range_capped_to_window_keeps_offcenter_in_bounds() {
        let c = AxisConstraints {
            min_pos: Some(0.0),
            max_pos: Some(10.0),
            max_range: Some(100.0),
            ..Default::default()
        };
        // max_range=100 is capped to the 10-wide window (silx update sanity),
        // so the span-20 off-center view [2, 22] shrinks to the window and
        // shifts fully in bounds instead of overshooting the far edge.
        let (lo, hi) = c.apply(2.0, 22.0);
        assert!((lo - 0.0).abs() < 1e-10, "lo={lo}");
        assert!((hi - 10.0).abs() < 1e-10, "hi={hi}");
    }

    #[test]
    fn axis_constraints_one_end_out_shifts_within_both_bounds() {
        let c = AxisConstraints {
            min_pos: Some(0.0),
            max_pos: Some(10.0),
            ..Default::default()
        };
        // View [-2, 3] (span 5) fits the window; only the low end is out, so
        // the window shifts right to [0, 5] without touching the span.
        let (lo, hi) = c.apply(-2.0, 3.0);
        assert!((lo - 0.0).abs() < 1e-10, "lo={lo}");
        assert!((hi - 5.0).abs() < 1e-10, "hi={hi}");
    }

    #[test]
    fn reset_zoom_and_zoom_back_honor_the_constraints() {
        let mut plot = Plot::new(0);
        plot.set_data_margins(DataMargins::default());
        plot.limits = (-50.0, 50.0, -50.0, 50.0);
        plot.push_limits();
        plot.x_constraints.min_pos = Some(0.0);
        plot.y_constraints.max_range = Some(4.0);

        assert!(plot.zoom_back());
        assert_eq!(plot.limits, (0.0, 100.0, -2.0, 2.0));

        plot.reset_zoom_to_data_range(DataRange {
            x: Some((-10.0, 10.0)),
            y: Some((0.0, 10.0)),
            y2: None,
        });
        assert_eq!(plot.limits, (0.0, 20.0, 3.0, 7.0));
    }

    #[test]
    fn axis_constraints_degenerate_span_is_passthrough() {
        let c = AxisConstraints {
            min_range: Some(1.0),
            ..Default::default()
        };
        // Already-invalid spans return unchanged (guard against further corruption).
        assert_eq!(c.apply(5.0, 3.0), (5.0, 3.0));
    }

    #[test]
    fn right_axis_limits_exist_before_the_axis_is_drawn() {
        // silx `PlotWidget.__init__` gives the right axis 0..100 up front;
        // only an item on it makes the axis visible.
        let plot = Plot::new(0);
        assert_eq!(plot.y2, (0.0, 100.0));
        assert!(!plot.has_right_axis());
    }

    #[test]
    fn limits_history_starts_empty() {
        let plot = Plot::new(0);
        assert_eq!(plot.limits_history_len(), 0);
    }

    #[test]
    fn grid_defaults_to_none_like_silx() {
        // silx `PlotWidget` opens with `self._grid = None` (`PlotWidget.py:435`):
        // no grid until the user toggles `GridAction`.
        assert_eq!(Plot::new(0).grid, GraphGrid::None);
        assert_eq!(GraphGrid::default(), GraphGrid::None);
    }

    #[test]
    fn a_new_plot_starts_at_silx_default_limits() {
        // silx PlotWidget.__init__: setGraphXLimits(0, 100), setGraphYLimits(0, 100).
        assert_eq!(Plot::new(0).limits, (0.0, 100.0, 0.0, 100.0));
    }

    #[test]
    fn limits_history_push_then_zoom_back_restores_previous() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (0.0, 2.0);
        // Push the initial view, then change the view (as a zoom would).
        plot.push_limits();
        assert_eq!(plot.limits_history_len(), 1);
        plot.limits = (0.25, 0.75, 0.25, 0.75);
        plot.y2 = (0.5, 1.5);
        // zoom_back restores the pushed view (limits AND y2) and pops the entry.
        assert!(plot.zoom_back());
        assert_eq!(plot.limits, (0.0, 1.0, 0.0, 1.0));
        assert_eq!(plot.y2, (0.0, 2.0));
        assert_eq!(plot.limits_history_len(), 0);
    }

    #[test]
    fn zoom_back_on_empty_history_returns_false_and_keeps_view() {
        // Boundary: empty stack -> zoom_back is a no-op returning false (silx
        // pop() returns False on empty history).
        let mut plot = Plot::new(0);
        plot.limits = (1.0, 2.0, 3.0, 4.0);
        assert!(!plot.zoom_back());
        assert_eq!(plot.limits, (1.0, 2.0, 3.0, 4.0));
    }

    #[test]
    fn user_reset_verbs_arm_scroll_guard_but_low_level_refit_does_not() {
        // Invariant: the user-facing reset VERBS (`reset_zoom`, `zoom_back`) arm
        // `reset_scroll_guard` so residual pointer-scroll momentum cannot
        // immediately re-zoom the restored view. The low-level
        // `reset_zoom_to_data_range` — which the widget's
        // autoscale-refit-on-content-change funnels through on every add/clear —
        // must NOT arm it, or every rebuilt curve would swallow the next
        // wheel-zoom. Boundaries: fresh plot unarmed; low-level refit does not arm;
        // reset_zoom arms; a successful (history non-empty) zoom_back arms; an
        // empty-history zoom_back restores nothing and leaves the flag untouched.
        let mut plot = Plot::new(0);
        assert!(!plot.reset_scroll_guard, "fresh plot is unarmed");

        // Low-level refit == the autoscale path: must leave the guard untouched.
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((0.0, 1.0)),
            y: Some((0.0, 1.0)),
            y2: None,
        });
        assert!(
            !plot.reset_scroll_guard,
            "low-level reset-to-data (the autoscale refit path) must not arm the guard"
        );

        // The user-facing reset_zoom verb arms it.
        plot.reset_zoom();
        assert!(plot.reset_scroll_guard, "reset_zoom arms the guard");

        // A successful zoom_back arms after an explicit disarm.
        plot.reset_scroll_guard = false;
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.push_limits();
        plot.limits = (2.0, 3.0, 2.0, 3.0);
        assert!(plot.zoom_back(), "restored a pushed view");
        assert!(plot.reset_scroll_guard, "zoom_back arms the guard");

        // Empty-history zoom_back restores nothing: it must not arm.
        plot.reset_scroll_guard = false;
        assert!(!plot.zoom_back(), "empty history restores nothing");
        assert!(
            !plot.reset_scroll_guard,
            "a no-op zoom_back leaves the guard as-is"
        );
    }

    #[test]
    fn limits_history_is_lifo_and_unbounded() {
        // silx LimitsHistory is a plain list (no depth cap); pushes stack LIFO.
        let mut plot = Plot::new(0);
        for i in 0..1000 {
            plot.limits = (i as f64, i as f64 + 1.0, 0.0, 1.0);
            plot.push_limits();
        }
        assert_eq!(plot.limits_history_len(), 1000);
        // Pop order is last-in-first-out.
        assert!(plot.zoom_back());
        assert_eq!(plot.limits, (999.0, 1000.0, 0.0, 1.0));
        assert!(plot.zoom_back());
        assert_eq!(plot.limits, (998.0, 999.0, 0.0, 1.0));
        assert_eq!(plot.limits_history_len(), 998);
    }

    #[test]
    fn clear_limits_history_empties_the_stack() {
        let mut plot = Plot::new(0);
        plot.push_limits();
        plot.push_limits();
        assert_eq!(plot.limits_history_len(), 2);
        plot.clear_limits_history();
        assert_eq!(plot.limits_history_len(), 0);
        assert!(!plot.zoom_back());
    }

    #[test]
    fn transform_y2_shares_left_x_and_maps_its_own_y() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 100.0);
        plot.y2 = (-1.0, 1.0);
        let left = plot.transform(area());
        let right = plot.transform_y2(area());

        // X axis is shared exactly, so curves on both axes align in X.
        assert_eq!(left.x, right.x);
        // The right axis maps its own y2 range: y2_min at the bottom edge, y2_max
        // at the top edge of the same area.
        let bottom = right.data_to_pixel(0.0, -1.0).y;
        let top = right.data_to_pixel(0.0, 1.0).y;
        assert!((bottom - area().bottom()).abs() <= 1e-3, "{bottom}");
        assert!((top - area().top()).abs() <= 1e-3, "{top}");
    }

    #[test]
    fn transform_y2_follows_the_left_axis_inversion_and_scale() {
        // silx GLPlotFrame shares one `isYAxisInverted` (:707, :752, :796) and
        // BackendOpenGL.setYAxisScale (:1580-1589) sets both Y axes' scale.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 1.0, 1000.0);
        plot.y2 = (1.0, 1000.0);
        plot.y_inverted = true;
        let t = plot.transform_y2(area());
        assert!(
            (t.data_to_pixel(0.0, 1.0).y - area().top()).abs() < 1e-3,
            "inverted"
        );
        plot.y_inverted = false;
        plot.y_scale = Scale::Log10;
        let t = plot.transform_y2(area());
        let expected = area().bottom() + (area().top() - area().bottom()) / 3.0;
        assert!(
            (t.data_to_pixel(0.0, 10.0).y - expected).abs() < 1e-2,
            "log"
        );
    }

    #[test]
    fn transform_extra_follows_the_left_axis_inversion() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 1.0);
        plot.y_inverted = true;
        let i = plot.add_extra_axis(AxisSide::Right);
        plot.extra_axis_mut(i).unwrap().range = Some((-1.0, 1.0));
        let t = plot.transform_extra(i, area()).expect("extra transform");
        assert!((t.data_to_pixel(0.0, -1.0).y - area().top()).abs() < 1e-3);
    }

    #[test]
    fn autoscale_defaults_on_for_all_axes() {
        let plot = Plot::new(0);
        assert!(plot.x_autoscale());
        assert!(plot.y_autoscale());
        assert!(plot.y2_autoscale());
    }

    #[test]
    fn reset_zoom_refits_only_autoscale_on_axes() {
        // X autoscale off: X range preserved; Y autoscale on: Y refit to data.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(true);
        // The caller gives the fixed X axis as its own limits.
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((0.0, 1.0)),
            y: Some((-5.0, 5.0)),
            y2: None,
        });
        // X preserved (autoscale off), Y refit (autoscale on).
        assert_eq!(plot.limits, (0.0, 1.0, -5.0, 5.0));
    }

    #[test]
    fn reset_zoom_refits_x_when_only_x_autoscale_on() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_x_autoscale(true);
        plot.set_y_autoscale(false);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((10.0, 20.0)),
            y: Some((0.0, 1.0)),
            y2: None,
        });
        // X refit, Y preserved.
        assert_eq!(plot.limits, (10.0, 20.0, 0.0, 1.0));
    }

    #[test]
    fn reset_zoom_with_all_autoscale_off_is_noop() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (0.0, 2.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(false);
        plot.set_y2_autoscale(false);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((10.0, 20.0)),
            y: Some((-5.0, 5.0)),
            y2: Some((-1.0, 1.0)),
        });
        // Nothing changes: every axis pinned.
        assert_eq!(plot.limits, (0.0, 1.0, 0.0, 1.0));
        assert_eq!(plot.y2, (0.0, 2.0));
    }

    #[test]
    fn reset_zoom_axis_with_no_data_defaults_to_silx_home() {
        // Boundary: autoscale on but no data bounds -> the silx
        // _forceResetZoom default (1, 100) (PlotWidget.py:3326-3335), not the
        // preserved current range.
        let mut plot = Plot::new(0);
        plot.limits = (3.0, 7.0, 2.0, 8.0);
        plot.reset_zoom_to_data_range(DataRange {
            x: None,
            y: Some((-1.0, 1.0)),
            y2: None,
        });
        // X has no data -> (1, 100); Y refit from data.
        assert_eq!(plot.limits, (1.0, 100.0, -1.0, 1.0));
    }

    #[test]
    fn reset_zoom_empty_data_resets_to_silx_home_view() {
        // An itemless reset is silx's (1, 100)/(1, 100) home view, not a
        // no-op (PlotWidget.py:3326-3335).
        let mut plot = Plot::new(0);
        plot.limits = (3.0, 7.0, 2.0, 8.0);
        plot.reset_zoom_to_data_range(DataRange::default());
        assert_eq!(plot.limits, (1.0, 100.0, 1.0, 100.0));
        // No right data: the right limits follow the left range
        // (`_forceResetZoom` `yr = yl`).
        assert_eq!(plot.y2, (1.0, 100.0));
    }

    #[test]
    fn reset_zoom_right_axis_only_data_refits_left_from_right() {
        // silx _forceResetZoom: `ranges.y is None` with yright present -> the
        // LEFT axis adopts ranges.yright, and X refits from its own data
        // (PlotWidget.py:3330-3335). This is the y2-only-plot refit.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (0.0, 1.0);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((10.0, 20.0)),
            y: None,
            y2: Some((100.0, 200.0)),
        });
        assert_eq!(plot.limits, (10.0, 20.0, 100.0, 200.0));
        assert_eq!(plot.y2, (100.0, 200.0));
    }

    #[test]
    fn reset_zoom_y2_with_no_data_adopts_left_range() {
        // silx _forceResetZoom: `ranges.yright is None` -> y2 := (ymin, ymax)
        // (PlotWidget.py:3331-3332). Only applies when a right axis exists.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (50.0, 60.0);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((10.0, 20.0)),
            y: Some((-5.0, 5.0)),
            y2: None,
        });
        assert_eq!(plot.limits, (10.0, 20.0, -5.0, 5.0));
        assert_eq!(plot.y2, (-5.0, 5.0));
    }

    #[test]
    fn force_reset_zoom_ignores_autoscale_flags() {
        // silx _forceResetZoom "does not check axis autoscale"
        // (PlotWidget.py:3308-3315): every axis refits even when pinned.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(false);
        plot.set_y2_autoscale(false);
        plot.force_reset_zoom_to_data_range(DataRange {
            x: Some((10.0, 20.0)),
            y: Some((-5.0, 5.0)),
            y2: None,
        });
        assert_eq!(plot.limits, (10.0, 20.0, -5.0, 5.0));
    }

    #[test]
    fn reset_zoom_log_axis_forces_autoscale_when_lower_limit_nonpositive() {
        // X is log with a <= 0 lower limit and autoscale OFF; silx forces it on.
        let mut plot = Plot::new(0);
        plot.x_scale = Scale::Log10;
        plot.limits = (-1.0, 100.0, 0.0, 1.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(false);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((1.0, 1000.0)),
            y: Some((0.0, 1.0)),
            y2: None,
        });
        // X refit despite autoscale off (forced by log + nonpositive lower).
        assert_eq!(plot.limits.0, 1.0);
        assert_eq!(plot.limits.1, 1000.0);
        // Y stays pinned.
        assert_eq!((plot.limits.2, plot.limits.3), (0.0, 1.0));
    }

    #[test]
    fn grid_color_defaults_to_silx_grey() {
        // silx PlotWidget `_gridColor = 0.7, 0.7, 0.7, 1.0`.
        let plot = Plot::new(0);
        assert_eq!(plot.grid_color(), Some(Color32::from_gray(179)));
    }

    #[test]
    fn grid_color_none_follows_foreground() {
        let mut plot = Plot::new(0);
        plot.set_grid_color(None);
        let fg = Color32::from_rgb(200, 200, 200);
        assert_eq!(plot.effective_grid_color(fg), fg);
    }

    #[test]
    fn grid_color_explicit_overrides_foreground() {
        let mut plot = Plot::new(0);
        let grid = Color32::from_rgb(64, 64, 64);
        let fg = Color32::from_rgb(200, 200, 200);
        plot.set_grid_color(Some(grid));
        assert_eq!(plot.grid_color(), Some(grid));
        // Explicit grid color wins over foreground.
        assert_eq!(plot.effective_grid_color(fg), grid);
    }

    #[test]
    fn set_grid_color_change_marks_full_dirty() {
        let mut plot = Plot::new(0);
        // Setting to the same value is a no-op for dirty.
        plot.set_grid_color(plot.grid_color());
        assert_eq!(plot.dirty(), DirtyState::Clean);
        // A real change marks dirty (silx _foregroundColorsUpdated).
        plot.set_grid_color(Some(Color32::RED));
        assert_eq!(plot.dirty(), DirtyState::Full);
    }

    #[test]
    fn axis_label_active_curve_wins_over_default() {
        // silx _setActiveItem: the active curve's label overrides the graph
        // default (_setCurrentLabel displays the active label when non-empty).
        assert_eq!(
            resolved_axis_label(Some("Energy"), Some("curve X")),
            "curve X"
        );
    }

    #[test]
    fn axis_label_falls_back_to_default_when_no_active() {
        // No active curve label -> the axis' own default label.
        assert_eq!(resolved_axis_label(Some("Energy"), None), "Energy");
        // Active label only -> active label.
        assert_eq!(resolved_axis_label(None, Some("curve X")), "curve X");
    }

    #[test]
    fn axis_label_empty_when_neither_set() {
        assert_eq!(resolved_axis_label(None, None), "");
    }

    #[test]
    fn axis_label_empty_active_falls_back_to_default() {
        // silx _setCurrentLabel treats "" as no label -> falls back to default.
        assert_eq!(resolved_axis_label(Some("Energy"), Some("")), "Energy");
        // Active label wins over a default even when the default is set.
        assert_eq!(resolved_axis_label(Some("Energy"), Some("Time")), "Time");
        // Both empty / unset -> empty.
        assert_eq!(resolved_axis_label(Some(""), Some("")), "");
        assert_eq!(resolved_axis_label(None, Some("")), "");
    }

    #[test]
    fn plot_axis_label_active_overrides_default() {
        let mut plot = Plot::new(0);
        plot.x_label = Some("X axis".to_string());
        // Active curve label overrides the explicit default (silx semantics).
        assert_eq!(plot.x_axis_label(Some("curve")), "curve");
        // Default shows when there is no active label.
        assert_eq!(plot.x_axis_label(None), "X axis");
        // No default on y -> active curve label.
        assert_eq!(plot.y_axis_label(Some("intensity")), "intensity");
        // No default, no active -> empty.
        assert_eq!(plot.y2_axis_label(None), "");
    }

    #[test]
    fn displayed_labels_resolve_active_override_against_default() {
        let mut plot = Plot::new(0);
        // Defaults set, no active override -> defaults are displayed.
        plot.x_label = Some("Energy".to_string());
        plot.y_label = Some("Counts".to_string());
        assert_eq!(plot.displayed_x_label().as_deref(), Some("Energy"));
        assert_eq!(plot.displayed_y_label().as_deref(), Some("Counts"));
        // y2 has neither default nor override -> nothing drawn.
        assert_eq!(plot.displayed_y2_label(), None);

        // Active overrides win over the defaults (silx _setActiveItem).
        plot.active_x_label = Some("Time".to_string());
        plot.active_y_label = Some("Intensity".to_string());
        assert_eq!(plot.displayed_x_label().as_deref(), Some("Time"));
        assert_eq!(plot.displayed_y_label().as_deref(), Some("Intensity"));

        // An empty override falls back to the default; an active y2 override with
        // no y2 default still drives the y2 label.
        plot.active_x_label = Some(String::new());
        plot.active_y2_label = Some("Right".to_string());
        assert_eq!(plot.displayed_x_label().as_deref(), Some("Energy"));
        assert_eq!(plot.displayed_y2_label().as_deref(), Some("Right"));
    }

    #[test]
    fn dirty_defaults_clean_and_autoreplot_on_and_axes_displayed() {
        let plot = Plot::new(0);
        assert_eq!(plot.dirty(), DirtyState::Clean);
        assert!(plot.autoreplot());
        assert!(plot.axes_displayed());
    }

    #[test]
    fn dirty_clean_overlay_only_becomes_overlay() {
        let mut plot = Plot::new(0);
        plot.set_dirty(true);
        assert_eq!(plot.dirty(), DirtyState::Overlay);
    }

    #[test]
    fn dirty_clean_full_becomes_full() {
        let mut plot = Plot::new(0);
        plot.set_dirty(false);
        assert_eq!(plot.dirty(), DirtyState::Full);
    }

    #[test]
    fn dirty_overlay_then_overlay_only_escalates_to_full() {
        // silx: once dirty, even an overlay-only mark sets _dirty = True.
        let mut plot = Plot::new(0);
        plot.set_dirty(true);
        assert_eq!(plot.dirty(), DirtyState::Overlay);
        plot.set_dirty(true);
        assert_eq!(plot.dirty(), DirtyState::Full);
    }

    #[test]
    fn dirty_full_then_overlay_only_stays_full() {
        let mut plot = Plot::new(0);
        plot.set_dirty(false);
        plot.set_dirty(true);
        assert_eq!(plot.dirty(), DirtyState::Full);
    }

    #[test]
    fn replot_clears_dirty_to_clean() {
        let mut plot = Plot::new(0);
        plot.set_dirty(false);
        assert_eq!(plot.dirty(), DirtyState::Full);
        plot.replot();
        assert_eq!(plot.dirty(), DirtyState::Clean);
    }

    #[test]
    fn set_axes_displayed_change_marks_full_dirty() {
        let mut plot = Plot::new(0);
        // No change -> no dirty.
        plot.set_axes_displayed(true);
        assert_eq!(plot.dirty(), DirtyState::Clean);
        // Change -> full dirty.
        plot.set_axes_displayed(false);
        assert!(!plot.axes_displayed());
        assert_eq!(plot.dirty(), DirtyState::Full);
    }

    #[test]
    fn pan_with_arrow_keys_defaults_true_and_set_does_not_dirty() {
        let mut plot = Plot::new(0);
        // silx PlotWidget._panWithArrowKeys = True.
        assert!(plot.pan_with_arrow_keys(), "default enabled");

        // setPanWithArrowKeys is a plain flag set: it never marks the plot dirty
        // (it only changes how a future key press is handled, not the frame).
        plot.set_pan_with_arrow_keys(false);
        assert!(!plot.pan_with_arrow_keys());
        assert_eq!(plot.dirty(), DirtyState::Clean, "toggling must not dirty");

        plot.set_pan_with_arrow_keys(true);
        assert!(plot.pan_with_arrow_keys());
        assert_eq!(plot.dirty(), DirtyState::Clean);
    }

    #[test]
    fn zoom_enabled_axes_default_true_and_set_does_not_dirty() {
        let mut plot = Plot::new(0);
        // silx ZoomEnabledAxesMenu: all axes checked by default.
        assert_eq!(plot.zoom_enabled_axes(), EnabledAxes::new(true, true, true));

        // setZoomEnabledAxes is a plain flag set (it only changes how a future
        // box zoom applies), so it must not mark the plot dirty.
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, false, true));
        assert_eq!(
            plot.zoom_enabled_axes(),
            EnabledAxes::new(true, false, true)
        );
        assert_eq!(plot.dirty(), DirtyState::Clean);

        plot.set_zoom_enabled_axes(EnabledAxes::new(false, true, false));
        assert_eq!(
            plot.zoom_enabled_axes(),
            EnabledAxes::new(false, true, false)
        );
        assert_eq!(plot.dirty(), DirtyState::Clean);
    }

    #[test]
    fn lines_start_empty_and_append() {
        let mut plot = Plot::new(0);
        assert!(plot.lines().is_empty());
        plot.add_line(Line::new(f64::INFINITY, 3.0));
        plot.add_line(Line::new(0.0, 1.0));
        assert_eq!(plot.lines().len(), 2);
        // lines_mut allows in-place edits.
        plot.lines_mut()[1].set_intercept(2.0);
        assert_eq!(plot.lines()[1].intercept(), 2.0);
        assert!(!plot.lines()[0].slope().is_finite());
    }

    #[test]
    fn tick_mode_defaults_numeric_and_sets_x_only() {
        let mut plot = Plot::new(0);
        assert_eq!(plot.x_tick_mode(), TickMode::Numeric);
        plot.set_x_tick_mode(TickMode::TimeSeries);
        assert_eq!(plot.x_tick_mode(), TickMode::TimeSeries);
        plot.set_x_tick_mode(TickMode::Numeric);
        assert_eq!(plot.x_tick_mode(), TickMode::Numeric);
    }

    #[test]
    fn time_zone_defaults_to_the_local_zone() {
        let local = TimeZone::local().unwrap_or(TimeZone::Utc);
        assert_eq!(Plot::new(0).x_time_zone(), local);
    }

    #[test]
    fn time_zone_round_trips() {
        let mut plot = Plot::new(0);
        let jst = TimeZone::FixedOffset {
            seconds_east: 32400,
        };
        plot.set_x_time_zone(jst);
        assert_eq!(plot.x_time_zone(), jst);
        plot.set_x_time_zone(TimeZone::Utc);
        assert_eq!(plot.x_time_zone(), TimeZone::Utc);
    }

    #[test]
    fn set_autoreplot_toggles() {
        let mut plot = Plot::new(0);
        plot.set_autoreplot(false);
        assert!(!plot.autoreplot());
        plot.set_autoreplot(true);
        assert!(plot.autoreplot());
    }

    #[test]
    fn show_colorbar_defaults_true() {
        // Backward compat: every plot draws its colorbar when it has a colormap
        // unless a caller (e.g. ImageView's internal image plot) opts out.
        let mut plot = Plot::new(0);
        assert!(plot.show_colorbar);
        plot.show_colorbar = false;
        assert!(!plot.show_colorbar);
    }

    #[test]
    fn data_margins_default_zero_and_noop() {
        let mut plot = Plot::new(0);
        assert_eq!(plot.data_margins(), DataMargins::default());
        plot.set_data_range(DataRange {
            x: Some((0.0, 10.0)),
            y: Some((0.0, 10.0)),
            y2: None,
        });
        plot.reset_zoom();
        // No margins -> exact data bounds.
        assert_eq!(plot.limits, (0.0, 10.0, 0.0, 10.0));
    }

    #[test]
    fn data_margins_linear_left_expands_xmin_by_ratio_of_range() {
        // 0.1 left margin on a [0, 10] range expands xmin by 10% of 10 = 1.
        let mut plot = Plot::new(0);
        plot.set_data_margins(DataMargins {
            x_min: 0.1,
            ..Default::default()
        });
        plot.set_data_range(DataRange {
            x: Some((0.0, 10.0)),
            y: Some((0.0, 10.0)),
            y2: None,
        });
        plot.reset_zoom();
        assert!(
            (plot.limits.0 - (-1.0)).abs() < 1e-9,
            "xmin={}",
            plot.limits.0
        );
        // xmax untouched (no right margin), y untouched (no y margins).
        assert_eq!(plot.limits.1, 10.0);
        assert_eq!((plot.limits.2, plot.limits.3), (0.0, 10.0));
    }

    #[test]
    fn data_margins_log_expands_in_log_space() {
        // Log X over [1, 100] (2 decades). A 0.1 left margin expands xmin by 10%
        // of the 2-decade range in log space: 10^(0 - 0.1*2) = 10^-0.2.
        let mut plot = Plot::new(0);
        plot.x_scale = Scale::Log10;
        plot.set_data_margins(DataMargins {
            x_min: 0.1,
            ..Default::default()
        });
        plot.set_data_range(DataRange {
            x: Some((1.0, 100.0)),
            y: Some((1.0, 100.0)),
            y2: None,
        });
        plot.reset_zoom();
        let expected = 10f64.powf(-0.2);
        assert!(
            (plot.limits.0 - expected).abs() < 1e-9,
            "xmin={} expected={expected}",
            plot.limits.0
        );
        assert_eq!(plot.limits.1, 100.0);
    }

    #[test]
    fn data_margins_asinh_expand_in_asinh_space() {
        // Expected values from silx `_addMargins("asinh", ...)`.
        let (lo, hi) = DataMargins::expand_axis(-100.0, 100.0, 0.1, 0.2, Scale::Asinh);
        assert!((lo - -288.5477707810609).abs() < 1e-9, "{lo}");
        assert!((hi - 832.5820459107742).abs() < 1e-9, "{hi}");
        let (lo, hi) = DataMargins::expand_axis(0.0, 1e6, 0.05, 0.05, Scale::Asinh);
        assert!((lo - -0.7907550659979667).abs() < 1e-9, "{lo}");
        assert!((hi - 2065625.0885502477).abs() < 1e-3, "{hi}");
    }

    #[test]
    fn data_margins_log_expand_in_log_space() {
        let (lo, hi) = DataMargins::expand_axis(1.0, 100.0, 0.1, 0.2, Scale::Log10);
        assert!((lo - 0.6309573444801932).abs() < 1e-12, "{lo}");
        assert!((hi - 251.18864315095797).abs() < 1e-9, "{hi}");
    }

    #[test]
    fn data_margins_log_skips_nonpositive_bound() {
        // Boundary: log axis with a non-positive lower bound -> margin skipped
        // (silx "Do not apply margins if limits < 0"), but the bound itself is
        // still the refit value.
        let (lo, hi) = DataMargins::expand_axis(0.0, 100.0, 0.1, 0.1, Scale::Log10);
        assert_eq!((lo, hi), (0.0, 100.0));
    }

    #[test]
    fn data_margins_apply_to_a_fixed_axis_too() {
        // silx `_resetZoom` ends in `setLimits(margins=True)` for every axis,
        // so the fixed X (given as its own limits) is margined as well.
        let mut plot = Plot::new(0);
        plot.limits = (5.0, 6.0, 0.0, 0.0);
        plot.set_x_autoscale(false);
        plot.set_data_margins(DataMargins {
            x_min: 0.5,
            y_min: 0.1,
            ..Default::default()
        });
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((5.0, 6.0)),
            y: Some((0.0, 10.0)),
            y2: None,
        });
        assert!((plot.limits.0 - 4.5).abs() < 1e-9, "xmin={}", plot.limits.0);
        assert!((plot.limits.2 + 1.0).abs() < 1e-9, "ymin={}", plot.limits.2);
    }

    #[test]
    fn data_range_is_empty_until_set() {
        let plot = Plot::new(0);
        let r = plot.data_range();
        assert_eq!(r, DataRange::default());
        assert!(r.x.is_none() && r.y.is_none() && r.y2.is_none());
    }

    #[test]
    fn reset_zoom_uses_cached_data_range() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_data_range(DataRange {
            x: Some((2.0, 4.0)),
            y: Some((6.0, 8.0)),
            y2: None,
        });
        plot.reset_zoom();
        assert_eq!(plot.limits, (2.0, 4.0, 6.0, 8.0));
    }

    #[test]
    fn reset_zoom_refits_y2_independently() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (0.0, 1.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(false);
        plot.set_y2_autoscale(true);
        plot.reset_zoom_to_data_range(DataRange {
            x: Some((0.0, 1.0)),
            y: Some((0.0, 1.0)),
            y2: Some((100.0, 200.0)),
        });
        // Only y2 refit.
        assert_eq!(plot.limits, (0.0, 1.0, 0.0, 1.0));
        assert_eq!(plot.y2, (100.0, 200.0));
    }

    #[test]
    fn keep_aspect_is_off_for_any_non_linear_axis() {
        // silx BackendOpenGL.isKeepDataAspectRatio (line 1619): False when any
        // axis scale is not linear, whatever the flag says.
        for (xs, ys, on) in [
            (Scale::Linear, Scale::Linear, true),
            (Scale::Linear, Scale::Asinh, false),
            (Scale::Asinh, Scale::Linear, false),
            (Scale::Log10, Scale::Linear, false),
        ] {
            let mut plot = Plot::new(0);
            plot.limits = (1.0, 10.0, 1.0, 10.0);
            plot.keep_aspect = true;
            plot.x_scale = xs;
            plot.y_scale = ys;
            assert_eq!(plot.keeps_data_aspect(), on, "{xs:?} {ys:?}");
            plot.fit_aspect(area());
            let t = plot.transform(area());
            assert_eq!(
                (t.x.min, t.x.max) != (1.0, 10.0) || (t.y.min, t.y.max) != (1.0, 10.0),
                on,
                "{xs:?} {ys:?}"
            );
        }
    }

    #[test]
    fn transform_y2_shares_aspect_expanded_x() {
        // With the aspect lock on, the left transform's X is expanded; the y2
        // transform must inherit that same expanded X (not the raw limits).
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.keep_aspect = true;
        plot.y2 = (0.0, 5.0);
        // Tall data: the Y dimension is kept, so X is the one expanded.
        plot.set_data_range(DataRange {
            x: Some((0.0, 1.0)),
            y: Some((0.0, 100.0)),
            y2: None,
        });
        plot.fit_aspect(area());
        let left = plot.transform(area());
        let right = plot.transform_y2(area());
        assert_eq!(left.x, right.x);
        // Sanity: the lock actually widened X beyond the raw [0, 10].
        assert!(left.x.min < 0.0 && left.x.max > 10.0, "{:?}", left.x);
    }

    // --- extra (stacked) Y axes ---

    #[test]
    fn add_extra_axis_returns_sequential_indices_and_keeps_side() {
        let mut plot = Plot::new(0);
        assert_eq!(plot.add_extra_axis(AxisSide::Right), 0);
        assert_eq!(plot.add_extra_axis(AxisSide::Left), 1);
        assert_eq!(plot.extra_axes().len(), 2);
        assert_eq!(plot.extra_axis(0).unwrap().side, AxisSide::Right);
        assert_eq!(plot.extra_axis(1).unwrap().side, AxisSide::Left);
        // A fresh extra axis has no range, is linear, and autoscales.
        let ax = plot.extra_axis(0).unwrap();
        assert_eq!(ax.range, None);
        assert_eq!(ax.scale, Scale::Linear);
        assert!(ax.autoscale);
        assert!(plot.extra_axis(2).is_none());
    }

    #[test]
    fn transform_extra_shares_left_x_and_maps_its_own_y() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 1.0);
        let i = plot.add_extra_axis(AxisSide::Right);
        // No range yet -> no transform (caller falls back to the left axis).
        assert!(plot.transform_extra(i, area()).is_none());
        plot.extra_axis_mut(i).unwrap().range = Some((-1.0, 1.0));
        let left = plot.transform(area());
        let extra = plot.transform_extra(i, area()).expect("extra transform");
        // Shares the left X axis exactly; maps its own Y range with the low value
        // at the bottom edge and the high value at the top edge.
        assert_eq!(left.x, extra.x);
        let bottom = extra.data_to_pixel(0.0, -1.0);
        let top = extra.data_to_pixel(0.0, 1.0);
        assert!((bottom.y - area().bottom()).abs() < 1e-3, "{bottom:?}");
        assert!((top.y - area().top()).abs() < 1e-3, "{top:?}");
        // An unknown index yields no transform.
        assert!(plot.transform_extra(99, area()).is_none());
    }

    #[test]
    fn transform_extra_honors_its_own_log_scale() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 1.0);
        let i = plot.add_extra_axis(AxisSide::Right);
        {
            let ax = plot.extra_axis_mut(i).unwrap();
            ax.range = Some((1.0, 1000.0));
            ax.scale = Scale::Log10;
        }
        let t = plot.transform_extra(i, area()).expect("extra transform");
        // Three decades: 10 lands one-third up from the bottom edge.
        let mid = t.data_to_pixel(0.0, 10.0).y;
        let expected = area().bottom() + (area().top() - area().bottom()) / 3.0;
        assert!((mid - expected).abs() < 1e-2, "{mid} vs {expected}");
    }

    #[test]
    fn reset_extra_axes_to_refits_only_autoscale_on_axes() {
        let mut plot = Plot::new(0);
        let a = plot.add_extra_axis(AxisSide::Right); // autoscale on (default)
        let b = plot.add_extra_axis(AxisSide::Left);
        plot.extra_axis_mut(a).unwrap().range = Some((0.0, 1.0));
        plot.extra_axis_mut(b).unwrap().range = Some((0.0, 1.0));
        plot.extra_axis_mut(b).unwrap().autoscale = false;
        plot.reset_extra_axes_to(&[Some((100.0, 200.0)), Some((-9.0, 9.0))]);
        // a refit to its data; b pinned (autoscale off).
        assert_eq!(plot.extra_axis(a).unwrap().range, Some((100.0, 200.0)));
        assert_eq!(plot.extra_axis(b).unwrap().range, Some((0.0, 1.0)));
    }

    #[test]
    fn reset_extra_axes_to_leaves_axis_with_no_data_unchanged() {
        let mut plot = Plot::new(0);
        let a = plot.add_extra_axis(AxisSide::Right);
        plot.extra_axis_mut(a).unwrap().range = Some((0.0, 1.0));
        // No data for this axis (empty slice / None entry) -> unchanged.
        plot.reset_extra_axes_to(&[None]);
        assert_eq!(plot.extra_axis(a).unwrap().range, Some((0.0, 1.0)));
        plot.reset_extra_axes_to(&[]);
        assert_eq!(plot.extra_axis(a).unwrap().range, Some((0.0, 1.0)));
    }

    #[test]
    fn reset_extra_axes_to_force_refits_nonpositive_log_axis() {
        let mut plot = Plot::new(0);
        let a = plot.add_extra_axis(AxisSide::Right);
        {
            let ax = plot.extra_axis_mut(a).unwrap();
            ax.scale = Scale::Log10;
            ax.autoscale = false; // even pinned, a log axis with lo<=0 refits
            ax.range = Some((-5.0, 5.0));
        }
        plot.reset_extra_axes_to(&[Some((1.0, 1000.0))]);
        assert_eq!(plot.extra_axis(a).unwrap().range, Some((1.0, 1000.0)));
    }

    // --- current-ROI selection invariant (Plot is the single owner) ---

    fn point_roi(i: usize) -> ManagedRoi {
        ManagedRoi::new(crate::core::roi::Roi::Point {
            x: i as f64,
            y: 0.0,
        })
    }

    #[test]
    fn roi_color_defaults_to_silx_red() {
        assert_eq!(Plot::new(0).roi_color, Color32::RED);
    }

    #[test]
    fn set_current_roi_highlights_exactly_one() {
        let mut plot = Plot::new(0);
        for i in 0..3 {
            plot.add_roi(point_roi(i));
        }

        plot.set_current_roi(Some(1));
        assert_eq!(plot.current_roi(), Some(1));
        assert!(!plot.rois[0].selected);
        assert!(plot.rois[1].selected);
        assert!(!plot.rois[2].selected);

        // Switching the current ROI moves the single highlight.
        plot.set_current_roi(Some(2));
        assert!(!plot.rois[1].selected);
        assert!(plot.rois[2].selected);

        // Clearing removes every highlight.
        plot.set_current_roi(None);
        assert_eq!(plot.current_roi(), None);
        assert!(plot.rois.iter().all(|r| !r.selected));
    }

    #[test]
    fn set_current_roi_out_of_range_clears_selection() {
        let mut plot = Plot::new(0);
        plot.add_roi(point_roi(0));
        plot.set_current_roi(Some(1));
        assert_eq!(plot.current_roi(), None);
        assert!(!plot.rois[0].selected);
    }

    #[test]
    fn remove_roi_adjusts_current_index() {
        let mut plot = Plot::new(0);
        for i in 0..3 {
            plot.add_roi(point_roi(i));
        }

        // Current after the removed index shifts down by one.
        plot.set_current_roi(Some(2));
        plot.remove_roi(0);
        assert_eq!(plot.current_roi(), Some(1));
        assert!(plot.rois[1].selected);

        // Removing the current ROI clears the selection.
        plot.set_current_roi(Some(1));
        plot.remove_roi(1);
        assert_eq!(plot.current_roi(), None);
        assert!(plot.rois.iter().all(|r| !r.selected));

        // Current before the removed index is unaffected.
        for i in 0..3 {
            plot.add_roi(point_roi(i));
        }
        plot.set_current_roi(Some(0));
        plot.remove_roi(2);
        assert_eq!(plot.current_roi(), Some(0));
        assert!(plot.rois[0].selected);
    }

    #[test]
    fn clear_rois_resets_current() {
        let mut plot = Plot::new(0);
        for i in 0..3 {
            plot.add_roi(point_roi(i));
        }
        plot.set_current_roi(Some(1));
        plot.clear_rois();
        assert_eq!(plot.current_roi(), None);
        assert!(plot.rois.is_empty());
    }

    /// silx sorts the base layer by z first: a z=0 shape added after a z=1
    /// curve still draws under it, but after an equal-z image added before it.
    #[test]
    fn base_draw_list_sorts_by_z_then_insertion() {
        let mut plot = Plot::new(0);
        let image = plot.next_draw_seq();
        let curve = plot.next_draw_seq().with_z(1.0);
        plot.gpu_stack = vec![image, curve];
        plot.add_shape(Shape::rectangle(0.0, 0.0, 1.0, 1.0).with_overlay(false));
        assert_eq!(
            plot.base_draw_list(),
            vec![BaseEntry::Gpu(0), BaseEntry::Shape(0), BaseEntry::Gpu(1)]
        );
    }
}
