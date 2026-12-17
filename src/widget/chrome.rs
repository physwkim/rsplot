//! Plot chrome drawn with egui's painter: frame, grid, ticks, tick labels, and
//! a vertical colorbar.
//!
//! Everything here derives from the same [`Transform`] that feeds the wgpu data
//! layer, so the axes and the image cannot drift apart (`doc/design.md` §4·§8).
//! Layout reserves fixed-pixel gutters for the labels and (optionally) the
//! colorbar; this is the chrome counterpart of silx's `_PlotWidget` margins.

use egui::epaint::TextShape;
use egui::{Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2, pos2, vec2};

use crate::core::dtime_ticks::{self, DateTime, TimeZone};
use crate::core::items::{LineStyle, Symbol, dots_per_inch, points_to_px};
use crate::core::marker::{Marker, MarkerFont, MarkerKind, TextAnchor};
use crate::core::plot::{BackendLook, GraphCursor, Plot};
use crate::core::plot::{GraphGrid, TickMode};
use crate::core::roi::{
    ArcGeometry, HandleKind, ManagedRoi, Roi, RoiHandle, RoiInteractionMode, arc_inner_radius,
    arc_outer_radius,
};
use crate::core::shape::{DrawSeq, Line, Shape, ShapeKind, triangulate_simple_polygon};
use crate::core::tick_format::{self, TickOffset};
use crate::core::ticklayout::{
    TICK_LABELS_PER_INCH_MICROSECONDS, adaptive_n_ticks, adaptive_n_ticks_density, nice_num,
};
use crate::core::transform::Margins;
use crate::core::transform::{Axis, AxisSide, GL_TIE_SHIFT, Scale, Transform, YAxis};
use crate::core::triangles::Triangles;
use crate::widget::interaction;
use crate::widget::plot_font::{self, Raster};

/// Colors used to draw the chrome, resolved from the plot's own foreground,
/// grid and background colours (never from the host egui theme).
pub struct Style {
    /// Frame, tick marks, and colorbar border.
    pub axis: Color32,
    /// Grid lines inside the data area (faint).
    pub grid: Color32,
    /// Tick label text.
    pub text: Color32,
    /// Background fill behind the crosshair coordinate readout.
    pub readout_bg: Color32,
}

impl Style {
    /// Axes, frame, ticks and label text take `foreground`; the grid takes
    /// `grid` or, when `None`, the foreground (silx `setForegroundColor` /
    /// `setGridColor`); the readout sits on `background`.
    pub fn new(foreground: Color32, background: Color32, grid: Option<Color32>) -> Self {
        Self {
            axis: foreground,
            grid: grid.unwrap_or(foreground),
            text: foreground,
            readout_bg: crate::core::color::with_alpha(background, 210),
        }
    }
}

/// Where the data area and (optional) colorbar sit inside the widget rect.
pub struct ChromeLayout {
    /// The plot frame rect the margins apply to (the widget rect minus the
    /// interactive colorbar column).
    pub plot: Rect,
    /// Rect the data layer (image/curve) and axes occupy.
    pub data_area: Rect,
    /// Colorbar strip rect, or `None` when the plot has no colormap.
    pub colorbar: Option<Rect>,
    /// Tick/label placement for each extra Y axis, aligned by index to the
    /// requested [`ChromeRequest::extra`] (and thus to `Plot::extra`), from
    /// the text the layout measured ([`extra_slots`]). Empty when no extra
    /// axes are requested or the axes are hidden.
    pub extra: Vec<ExtraAxisSlot>,
}

/// One extra Y axis to reserve gutter space for, in [`ChromeRequest::extra`].
#[derive(Clone, Copy, Debug)]
pub struct ExtraAxisChrome {
    /// Which gutter the axis stacks into.
    pub side: AxisSide,
    /// Whether the axis has a label. Unused by the layout, which sizes the
    /// title from the measured [`AxisText::extra`].
    pub label: bool,
}

/// Where an extra Y axis' spine, ticks, and label are drawn, computed by
/// [`extra_slots`]. `baseline_x` is the x of the vertical spine (ticks extend
/// outward from it); `label_x` is the x of the rotated axis-label center.
#[derive(Clone, Copy, Debug)]
pub struct ExtraAxisSlot {
    /// Which gutter the axis is drawn in.
    pub side: AxisSide,
    /// X of the axis spine (data-area-facing edge of the slot).
    pub baseline_x: f32,
    /// X of the rotated axis-label center (outer edge of the slot).
    pub label_x: f32,
}

/// Tick mark length, logical px: silx's 5 * devicePixelRatio device px
/// (GLPlotFrame.py:70, _PlotAxis.py:224).
const TICK_LENGTH: f32 = 5.0;

// The interactive (histogram) colorbar takes a column for the whole
// HistogramColorBar (value histogram + gradient strip + level labels). Matches `INTERACTIVE_COLORBAR_WIDTH` in `high_level.rs`.
const CBAR_INTERACTIVE_WIDTH: f32 = 175.0;

/// What the chrome lays out around the data area: the plot's margins, plus the
/// interactive colorbar column and the extra axes.
#[derive(Clone, Default)]
pub struct ChromeRequest {
    /// silx `setAxesMargins`: the one rule that sizes the data area. Titles,
    /// axis labels and ticks are drawn inside it.
    pub margins: Margins,
    /// The interactive histogram colorbar (drag-to-set levels), a column at the
    /// right edge outside the margins. The static `ColorBarWidget` is not
    /// chrome: the plot allocates it as a column beside the chrome rect.
    pub colorbar: bool,
    /// A secondary right (y2) axis; extra right axes stack past its text.
    pub y2: bool,
    /// Whether the axes (frame/ticks/labels) are *hidden* (the inverse of silx
    /// `isAxesDisplayed`). The margins are then zero so the data area fills the
    /// plot rect, silx `setAxesDisplayed(False)` -> `setAxesMargins(0, 0, 0, 0)`
    /// (`PlotWidget.py:2838-2851`). The widget sets it from
    /// `!Plot::axes_displayed()`.
    pub axes_hidden: bool,
    /// Extra Y axes to stack beside the data area, in `Plot::extra` order. An
    /// rsplot extension (silx has no extra axes): they stack past the y and
    /// y2 axes' text, and [`layout_clearing`] grows the gutters to hold them.
    /// Honored only when the axes are shown.
    pub extra: Vec<ExtraAxisChrome>,
}

/// Clear room between an axis' tick labels and its title, logical px.
const TITLE_GAP: f32 = 4.0;

/// Clear room between an axis' text and the spine of the axis stacked past
/// it, whose tick marks point back across it.
const STACK_GAP: f32 = TICK_LENGTH + TITLE_GAP;

/// How far one axis' text reaches out from its spine, logical px: its tick
/// labels as drawn (with the x axis' offset text, which sits in the title's
/// band), from the spine to their far edge, its title's thickness across the
/// axis (`0` without one), and how far a y axis' offset text, set above the
/// data area, reaches out past the spine.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisReach {
    pub ticks: f32,
    pub title: f32,
    pub offset: f32,
}

impl AxisReach {
    /// The gutter the labels and the title take side by side; without a
    /// title the gutter is silx's, the labels running out of it as in silx.
    pub fn room(self) -> f32 {
        if self.title > 0.0 {
            self.ticks + TITLE_GAP + self.title
        } else {
            0.0
        }
    }

    /// How far the labels, or the offset text above them, reach out from
    /// the spine: in a stack the title sits past both, as it may run above
    /// the data area.
    pub fn band(self) -> f32 {
        self.ticks.max(self.offset)
    }

    /// How far the text reaches out from the spine in a stack, the title
    /// past the [`band`](Self::band): an axis stacked past this one starts
    /// there.
    pub fn width(self) -> f32 {
        if self.title > 0.0 {
            self.band() + TITLE_GAP + self.title
        } else {
            self.band()
        }
    }
}

/// The [`AxisReach`] of the x axis below the data area, the y axis left of it,
/// the y2 axis right of it and each extra axis (zero when not drawn).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AxisText {
    pub bottom: AxisReach,
    pub left: AxisReach,
    pub right: AxisReach,
    /// In [`ChromeRequest::extra`] order; a missing entry has no text.
    pub extra: Vec<AxisReach>,
}

impl AxisText {
    /// The gutters below, left and right of the data area this text takes,
    /// with the extra axes `req` asks for stacked past the y and y2 axes.
    pub fn gutters(&self, req: &ChromeRequest) -> [f32; 3] {
        let [left, right] = stack(req, self).ends;
        [
            self.bottom.room(),
            left.unwrap_or(self.left.room()),
            right.unwrap_or(self.right.room()),
        ]
    }

    /// Whether the gutters around `area` in `plot` hold this text.
    pub fn fits(&self, plot: Rect, area: Rect, req: &ChromeRequest) -> bool {
        let [bottom, left, right] = self.gutters(req).map(f32::ceil);
        bottom <= plot.bottom() - area.bottom()
            && left <= area.left() - plot.left()
            && right <= plot.right() - area.right()
    }
}

/// The extra axes stacked out from the data area, each [`STACK_GAP`] past
/// the text of the axis before it on its side: the y axis on the left, the y2
/// axis on the right, or the frame itself without one.
struct Stack {
    /// Each extra axis' side, and its spine's and title centre's distances
    /// out from the data area's edge.
    slots: Vec<(AxisSide, f32, f32)>,
    /// How far the left and the right stacks reach, `None` without extra
    /// axes on that side.
    ends: [Option<f32>; 2],
}

fn stack(req: &ChromeRequest, text: &AxisText) -> Stack {
    let mut reach = [Some(text.left.width()), req.y2.then(|| text.right.width())];
    let mut ends = [None; 2];
    let slots = req
        .extra
        .iter()
        .enumerate()
        .map(|(i, ax)| {
            let k = match ax.side {
                AxisSide::Left => 0,
                AxisSide::Right => 1,
            };
            let own = text.extra.get(i).copied().unwrap_or_default();
            let spine = reach[k].map_or(0.0, |r| r + STACK_GAP);
            reach[k] = Some(spine + own.width());
            ends[k] = reach[k];
            (
                ax.side,
                spine,
                spine + own.band() + TITLE_GAP + 0.5 * own.title,
            )
        })
        .collect();
    Stack { slots, ends }
}

/// Where the extra axes `req` asks for sit beside `area`, each stacked past
/// the `text` of the axis before it on its side.
pub fn extra_slots(area: Rect, req: &ChromeRequest, text: &AxisText) -> Vec<ExtraAxisSlot> {
    if req.axes_hidden {
        return Vec::new();
    }
    stack(req, text)
        .slots
        .into_iter()
        .map(|(side, spine, label)| match side {
            AxisSide::Left => ExtraAxisSlot {
                side,
                baseline_x: area.left() - spine,
                label_x: area.left() - label,
            },
            AxisSide::Right => ExtraAxisSlot {
                side,
                baseline_x: area.right() + spine,
                label_x: area.right() + label,
            },
        })
        .collect()
}

/// Size the data area by the margins (silx `GLPlotFrame.margins`) and place the
/// interactive colorbar column and the extra axes, stacked as if no axis had
/// text ([`layout_clearing`] stacks them past the text it measures). The
/// colorbar column is taken from the right of `full` before the margins apply,
/// as silx's `ColorBarWidget` sits outside the plot widget.
pub fn layout(full: Rect, req: &ChromeRequest) -> ChromeLayout {
    let plot = plot_rect(full, req);
    let margins = if req.axes_hidden {
        Margins::ZERO
    } else {
        req.margins
    };
    place(
        full,
        plot,
        margins.data_area(plot),
        req,
        &AxisText::default(),
    )
}

/// [`layout`] with each gutter grown past silx's margin where the axis' tick
/// labels and title, as `measure` finds them for a data area, do not fit side
/// by side (silx keeps its margins and draws the title over wide labels), or
/// where the extra axes stacked past them do not fit. Returns the text
/// `measure` finds for the returned data area.
pub fn layout_clearing(
    full: Rect,
    req: &ChromeRequest,
    measure: impl Fn(Rect) -> AxisText,
) -> (ChromeLayout, AxisText) {
    let silx = layout(full, req);
    if req.axes_hidden {
        return (silx, AxisText::default());
    }
    let (plot, silx_area) = (silx.plot, silx.data_area);
    let area_for = |[bottom, left, right]: [f32; 3]| {
        let mut area = silx_area;
        area.max.y = area.max.y.min(plot.bottom() - bottom);
        if area.height() < 1.0 {
            area.max.y = silx_area.max.y;
        }
        area.min.x = area.min.x.max(plot.left() + left);
        area.max.x = area.max.x.min(plot.right() - right);
        if area.width() < 1.0 {
            (area.min.x, area.max.x) = (silx_area.min.x, silx_area.max.x);
        }
        area
    };
    // The labels follow the area (tick count, and the range under the aspect
    // lock), so measure again until the area holds what it shows. The gutters
    // only grow, which ends the search.
    let mut gutters = [0.0f32; 3];
    let mut area = silx_area;
    loop {
        let text = measure(area);
        for (gutter, room) in gutters.iter_mut().zip(text.gutters(req)) {
            *gutter = gutter.max(room.ceil());
        }
        let next = area_for(gutters);
        if next == area {
            return (place(full, plot, area, req, &text), text);
        }
        area = next;
    }
}

/// The rect the margins apply to: `full` less the interactive colorbar column.
fn plot_rect(full: Rect, req: &ChromeRequest) -> Rect {
    if req.colorbar {
        Rect::from_min_max(
            full.min,
            pos2(
                (full.right() - CBAR_INTERACTIVE_WIDTH).max(full.left()),
                full.bottom(),
            ),
        )
    } else {
        full
    }
}

/// The colorbar column and the extra axes around `data_area`.
fn place(
    full: Rect,
    plot: Rect,
    data_area: Rect,
    req: &ChromeRequest,
    text: &AxisText,
) -> ChromeLayout {
    let colorbar = req.colorbar.then(|| {
        Rect::from_min_max(
            pos2(plot.right(), data_area.top()),
            pos2(full.right(), data_area.bottom()),
        )
    });
    ChromeLayout {
        plot,
        data_area,
        colorbar,
        extra: extra_slots(data_area, req, text),
    }
}

/// "Nice" tick values within `[min, max]` plus the step between them. `n_ticks`
/// is silx's target tick count (`ticklayout.niceNumbers`' `nTicks`): the span is
/// divided by `n_ticks` (silx `vrange / nTicks`), NOT by `n_ticks − 1` — silx
/// deviates from Heckbert's classic `/(nTicks−1)` here, so matching it needs the
/// bare `n_ticks` divisor.
///
/// Where silx's step leaves fewer than two ticks inside, the next finer nice
/// step is taken (2 for 5, 1 for 2, 0.5 for 1) until two are: rsplot's rule,
/// not silx's, so every linear axis reads at least two labels.
pub fn nice_ticks(min: f64, max: f64, n_ticks: usize) -> (Vec<f64>, f64) {
    // partial_cmp (not `max > min`) so NaN limits fall through to "no ticks".
    let ascending = matches!(max.partial_cmp(&min), Some(std::cmp::Ordering::Greater));
    if !ascending || n_ticks < 2 {
        return (Vec::new(), 1.0);
    }
    let range = nice_num(max - min, false);
    let mut step = nice_num(range / n_ticks as f64, true);
    let mut ticks = ticks_within(min, max, step);
    // A step no more than half the span has two multiples inside it.
    while ticks.len() < 2 && step > (max - min) / 2.0 {
        step = finer_nice_step(step);
        ticks = ticks_within(min, max, step);
    }
    (ticks, step)
}

/// The nice step below `step` in silx's 1, 2, 5 sequence.
fn finer_nice_step(step: f64) -> f64 {
    let mantissa = step / 10f64.powf(step.log10().floor());
    // 5 → 2; 2 → 1 and 1 → 0.5, a 1 reading as 10 where log10 rounds down.
    if (3.0..7.0).contains(&mantissa) {
        step * 0.4
    } else {
        step * 0.5
    }
}

/// The multiples of `step` within `[min, max]`.
fn ticks_within(min: f64, max: f64, step: f64) -> Vec<f64> {
    let start = (min / step).floor() * step;
    let end = (max / step).ceil() * step;
    let n = ((end - start) / step).round() as i64;
    let mut ticks = Vec::new();
    for i in 0..=n {
        let v = start + i as f64 * step;
        if v >= min - step * 1e-6 && v <= max + step * 1e-6 {
            ticks.push(v);
        }
    }
    ticks
}

/// silx `niceNumbersForLog10`'s default tick count (`ticklayout.py:205`).
const LOG_NUM_TICKS: usize = 5;

/// Tolerance for the decade-boundary inclusion test, so a decade landing exactly
/// on `log_min`/`log_max` (e.g. `log10(1000) == 3`) is not dropped by float error.
const LOG_TICK_EPS: f64 = 1e-9;

/// silx `niceNumbersForLog10` (`ticklayout.py:193-218`) plus the `dataMin <= 0`
/// clamp (`GLPlotFrame.py:371-375`): resolve `[min, max]` into integer log10 tick
/// bounds `(tick_min_log, tick_max_log, spacing)` and the clamped data bounds
/// `(lo, hi)`. Wide ranges coarsen — for `> LOG_NUM_TICKS` decades the spacing is
/// `floor(rangelog / LOG_NUM_TICKS)` with the bounds re-anchored to spacing
/// multiples. A non-positive lower bound is clamped to 1.0 (and `hi` pulled up to
/// match) so a log axis over non-positive limits still yields ticks. `None` for a
/// non-finite or degenerate (`lo == hi`) range.
fn log10_tick_layout(min: f64, max: f64) -> Option<(i32, i32, i32, f64, f64)> {
    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    let mut lo = min;
    let mut hi = max;
    if lo <= 0.0 {
        lo = 1.0;
        if hi < lo {
            hi = 1.0;
        }
    }
    if lo == hi {
        return None;
    }
    let mut graph_min_log = lo.log10().floor();
    let mut graph_max_log = hi.log10().ceil();
    let range_log = graph_max_log - graph_min_log;
    let spacing = if range_log <= LOG_NUM_TICKS as f64 {
        1.0
    } else {
        let s = (range_log / LOG_NUM_TICKS as f64).floor();
        graph_min_log = (graph_min_log / s).floor() * s;
        graph_max_log = (graph_max_log / s).ceil() * s;
        s
    };
    Some((
        graph_min_log as i32,
        graph_max_log as i32,
        spacing as i32,
        lo,
        hi,
    ))
}

/// Decade tick values within `[min, max]` for a log10 axis — silx
/// `niceNumbersForLog10` layout (see [`log10_tick_layout`]): one tick per
/// `spacing` decades, coarsening on wide ranges, yielded where
/// `log_min <= log_pos <= log_max`. Empty for a non-finite or degenerate range;
/// a non-positive lower bound is clamped to 1.0 rather than rendering blank.
fn log_decade_ticks(min: f64, max: f64) -> Vec<f64> {
    let Some((tick_min, tick_max, spacing, lo, hi)) = log10_tick_layout(min, max) else {
        return Vec::new();
    };
    let (log_min, log_max) = (lo.log10(), hi.log10());
    let mut ticks = Vec::new();
    let mut logpos = tick_min;
    while logpos <= tick_max {
        let lp = logpos as f64;
        if lp >= log_min - LOG_TICK_EPS && lp <= log_max + LOG_TICK_EPS {
            ticks.push(10f64.powi(logpos));
        }
        logpos += spacing;
    }
    ticks
}

/// Axis log-decade tick label — silx `GLPlotFrame.py:395` `"1e%+03d" % logPos`:
/// the base-10 exponent, signed, zero-padded to at least two digits, e.g.
/// `1e+02`, `1e-06`, `1e+12`. The data axes label the exponent (matching silx's
/// GL frame).
fn format_axis_log_tick(v: f64) -> String {
    let logpos = v.log10().round() as i32;
    format!("1e{logpos:+03}")
}

/// An axis' labelled ticks and what their labels leave out, drawn at the
/// axis end by [`draw_offset_text`].
struct AxisTicks {
    ticks: TickList,
    offset: TickOffset,
}

impl AxisTicks {
    fn labels_only(ticks: TickList) -> Self {
        Self {
            ticks,
            offset: TickOffset::default(),
        }
    }

    /// silx's labels for `locs` on a linear axis over `[min, max]`.
    fn scalar(locs: Vec<f64>, min: f64, max: f64) -> Self {
        let (labels, offset) = tick_format::format_ticks(&locs, min, max);
        Self {
            ticks: locs.into_iter().zip(labels).collect(),
            offset,
        }
    }
}

/// Tick values plus their formatted labels for one axis: "nice" numbers on a
/// linear axis, one-per-decade on a log axis. The default [`TickMode::Numeric`]
/// path is unchanged.
fn axis_ticks(axis: &Axis, max_ticks: usize, length_in: f64) -> AxisTicks {
    axis_ticks_with_mode(
        axis,
        max_ticks,
        length_in,
        TickMode::Numeric,
        TimeZone::Utc,
        0.0,
    )
}

/// As [`axis_ticks`] but honoring the axis [`TickMode`]. With
/// [`TickMode::TimeSeries`] the axis data values are treated as epoch seconds
/// (UTC) and tick positions + labels are produced by [`dtime_ticks`] laid out
/// in `tz`'s wall-clock calendar (`calc_ticks_tz` / `format_ticks_tz`),
/// mirroring silx `NiceDateLocator` + `NiceAutoDateFormatter`
/// (`backends/BackendMatplotlib.py:153-242`). A TimeSeries tick mode is honored
/// only on a [`Scale::Linear`] axis (silx ties the time locator to the
/// linear/numeric axis); a log axis falls back to the numeric decade ticks.
/// `tz` is ignored outside the TimeSeries-on-linear path.
///
/// `time_offset` is the epoch corresponding to axis value `0` (rsplot extension;
/// see [`Plot::set_x_time_offset`](crate::Plot::set_x_time_offset)): under
/// TimeSeries the ticks are laid out over the absolute-epoch window
/// `[min + time_offset, max + time_offset]` and labeled as wall-clock, then each
/// tick position is shifted back by `time_offset` so it lands at the right pixel
/// in the axis's (possibly relative) value space. `0.0` (the default) means the
/// axis values already are epoch seconds — unchanged behavior. Ignored outside
/// the TimeSeries-on-linear path.
fn axis_ticks_with_mode(
    axis: &Axis,
    max_ticks: usize,
    length_in: f64,
    tick_mode: TickMode,
    tz: TimeZone,
    time_offset: f64,
) -> AxisTicks {
    if tick_mode == TickMode::TimeSeries && axis.scale == Scale::Linear {
        let (lo, hi) = if axis.max >= axis.min {
            (axis.min, axis.max)
        } else {
            (axis.max, axis.min)
        };
        let (lo_epoch, hi_epoch) = (lo + time_offset, hi + time_offset);
        // `max_ticks` is the adaptive (pixel-density) count, mirroring silx's
        // time axis, which runs the SAME `calcTicksAdaptive` density path as the
        // numeric axis (`GLPlotFrame.py:450-459`) — not a fixed count.
        let (ticks, spacing, unit) = dtime_ticks::calc_ticks_tz(lo_epoch, hi_epoch, max_ticks, tz);
        // `calc_ticks_tz` brackets one tick beyond each end (`include_first_beyond`
        // in `date_range`), so cull to the visible epoch window before formatting:
        // otherwise a bracket tick + label (and, with grid on, a grid line) paints
        // in the frame gutter, and the µs zero-strip in `format_ticks_tz` spans the
        // out-of-range labels. Mirrors silx `GLPlotFrame.py:460-462`
        // (`visibleDatetimes = (dt for dt in tickDateTimes if dtMin <= dt <= dtMax)`,
        // then `formatDatetimes` over the visible set). The numeric path already
        // culls inside `nice_ticks`.
        let visible: Vec<f64> = ticks
            .into_iter()
            .filter(|&epoch| epoch >= lo_epoch && epoch <= hi_epoch)
            .collect();
        let labels = dtime_ticks::format_ticks_tz(&visible, spacing, unit, tz);
        return AxisTicks::labels_only(
            visible
                .into_iter()
                .map(|epoch| epoch - time_offset)
                .zip(labels)
                .collect(),
        );
    }
    match axis.scale {
        Scale::Asinh => asinh_ticks(axis, length_in),
        Scale::Linear => AxisTicks::scalar(
            nice_ticks(axis.min, axis.max, max_ticks).0,
            axis.min,
            axis.max,
        ),
        Scale::Log10 => AxisTicks::labels_only(
            log_decade_ticks(axis.min, axis.max)
                .into_iter()
                .map(|v| (v, format_axis_log_tick(v)))
                .collect(),
        ),
    }
}

/// silx asinh axis ticks (`_PlotFrameCore.py:394-457`): linear in asinh space,
/// reverted and snapped to `sign·10^floor(log10|v|)`, deduplicated, with 0 added
/// across zero and ticks within 0.5 in of 0 dropped. Fewer than two survivors
/// fall back to the linear-in-asinh-space ticks, labelled as a linear axis.
fn asinh_ticks(axis: &Axis, length_in: f64) -> AxisTicks {
    let (lo, hi) = (axis.min, axis.max);
    if lo == hi || !lo.is_finite() || !hi.is_finite() {
        return AxisTicks::labels_only(Vec::new());
    }
    let n_ticks = (2 * ((1.3 * length_in).round_ties_even() as i64) / 2 + 1).max(3) as usize;
    let (smin, smax) = (Scale::Asinh.apply(lo), Scale::Asinh.apply(hi));
    let linspace: Vec<f64> = (0..n_ticks)
        .map(|i| {
            if i == n_ticks - 1 {
                smax
            } else {
                smin + i as f64 * ((smax - smin) / (n_ticks - 1) as f64)
            }
        })
        .map(|s| Scale::Asinh.revert(s))
        .collect();
    let mut ticks: Vec<f64> = linspace
        .iter()
        .map(|&v| v.signum() * 10f64.powf(v.abs().log10().floor()))
        .map(|v| if v.is_nan() { 0.0 } else { v })
        .filter(|v| v.is_finite() && lo <= *v && *v <= hi)
        .collect();
    let crossing = lo * hi < 0.0;
    if crossing {
        ticks.push(0.0);
    }
    ticks.sort_by(f64::total_cmp);
    ticks.dedup();
    if crossing {
        ticks.retain(|&v| {
            let d = length_in * (Scale::Asinh.apply(v) / (smax - smin)).abs();
            d == 0.0 || d >= 0.5
        });
    }
    if ticks.len() >= 2 {
        return AxisTicks::labels_only(
            ticks
                .into_iter()
                .map(|v| {
                    let label = if v == 0.0 {
                        "0".to_string()
                    } else {
                        let sign = if v < 0.0 { "-" } else { "" };
                        format!("{sign}1e{}", v.abs().log10().floor() as i32)
                    };
                    (v, label)
                })
                .collect(),
        );
    }
    AxisTicks::scalar(linspace, lo, hi)
}

fn log_minor_ticks(axis: &Axis) -> Vec<f64> {
    let Some((tick_min, tick_max, spacing, lo, hi)) = log10_tick_layout(axis.min, axis.max) else {
        return Vec::new();
    };
    // silx draws log sub-ticks only when the decade spacing is 1, i.e. no
    // coarsening (`GLPlotFrame.py:398`: `if step == 1`).
    if spacing != 1 {
        return Vec::new();
    }
    // frange(tickMin, tickMax, 1)[:-1] → decades tick_min..tick_max (drop the top
    // decade), each contributing 2..9 × 10^k within the clamped [lo, hi].
    let mut ticks = Vec::new();
    for k in tick_min..tick_max {
        let decade = 10f64.powi(k);
        for m in 2..10 {
            let v = m as f64 * decade;
            if lo <= v && v <= hi {
                ticks.push(v);
            }
        }
    }
    ticks
}

/// Unlabeled sub-ticks (tick marks, no grid line). silx emits them on log axes
/// only (`_PlotAxis._ticksGenerator`); linear axes have none.
fn minor_ticks(axis: &Axis) -> Vec<f64> {
    match axis.scale {
        Scale::Linear | Scale::Asinh => Vec::new(),
        Scale::Log10 => log_minor_ticks(axis),
    }
}

/// The labels of `ticks` an axis draws, each at `at(value)` px along it with
/// its galley: [`LabelCull`] leaves out one that would crowd the last kept,
/// by the galley's extent along the axis (`horizontal`: its width).
fn kept_labels(
    painter: &Painter,
    ticks: &[(f64, String)],
    font: &FontId,
    color: Color32,
    horizontal: bool,
    at: impl Fn(f64) -> f32,
) -> Vec<(f32, std::sync::Arc<egui::Galley>)> {
    let mut cull = LabelCull::default();
    let mut kept = Vec::new();
    for (v, label) in ticks {
        let p = at(*v);
        let galley = painter.layout_no_wrap(label.clone(), font.clone(), color);
        let size = galley.size();
        let half = 0.5 * if horizontal { size.x } else { size.y };
        if cull.admit(p - half, p + half) {
            kept.push((p, galley));
        }
    }
    kept
}

/// The width and height in device pixels of the [`TextImage`] of `galley`,
/// remembered per text in the context: rasterising a label takes a tenth of a
/// millisecond, and the layout measures the same labels every frame. The
/// sizes are dropped when they outgrow a few hundred texts.
fn image_size(painter: &Painter, galley: &egui::Galley, raster: Raster) -> Option<Vec2> {
    use std::collections::HashMap;
    type Sizes = HashMap<(String, bool, u32, u32), Option<Vec2>>;
    let ctx = painter.ctx();
    let em = galley
        .job
        .sections
        .first()
        .map_or(0.0, |s| s.format.font_id.size);
    let key = (
        galley.text().to_owned(),
        raster == Raster::Math,
        (em * ctx.pixels_per_point()).to_bits(),
        dots_per_inch(ctx).to_bits(),
    );
    let id = egui::Id::unique("rsplot-text-image-sizes");
    let known = ctx.data_mut(|d| d.get_temp_mut_or_default::<Sizes>(id).get(&key).copied());
    if let Some(size) = known {
        return size;
    }
    let size = TextImage::of(painter, galley, raster).map(|i| vec2(i.width, i.height));
    ctx.data_mut(|d| {
        let sizes = d.get_temp_mut_or_default::<Sizes>(id);
        if sizes.len() >= 512 {
            sizes.clear();
        }
        sizes.insert(key, size);
    });
    size
}

/// The [`AxisText`] of `plot` drawn with the data area `area`: the tick
/// labels [`draw_axes_with_x_tick_mode`], [`draw_y2_ticks`] and
/// [`draw_extra_y_ticks`] keep there, as far as their [`TextImage`] quads
/// reach, their offset texts, and the thickness of the x, y and y2 titles
/// [`draw_labels_clearing`] draws and of the extra axes' titles. None while
/// the axes are hidden.
pub fn axis_text(painter: &Painter, plot: &Plot, area: Rect) -> AxisText {
    if !plot.axes_displayed() {
        return AxisText::default();
    }
    let ctx = painter.ctx();
    let (ppp, dpi) = (ctx.pixels_per_point(), dots_per_inch(ctx));
    let font = plot_font::text_font(ctx);
    let t = plot.transform_fitted(area);
    let (xticks, yticks) = axis_tick_lists(
        &t,
        plot.x_max_ticks,
        plot.y_max_ticks,
        plot.x_tick_mode(),
        plot.x_time_zone(),
        plot.x_time_offset(),
        ctx,
    );
    let color = Color32::WHITE;
    let widest = |ticks: &[(f64, String)], t: &Transform| {
        kept_labels(painter, ticks, &font, color, false, |v| tick_y(t, v, ppp))
            .iter()
            .filter_map(|(_, g)| image_size(painter, g, Raster::Math))
            .fold(0.0f32, |w, s| w.max(s.x))
    };
    let tallest = kept_labels(painter, &xticks.ticks, &font, color, true, |v| {
        tick_x(&t, v, ppp)
    })
    .iter()
    .filter_map(|(_, g)| image_size(painter, g, Raster::Math))
    .fold(0.0f32, |h, s| h.max(s.y));
    let title = |label: Option<String>| {
        let galley = painter.layout_no_wrap(label.unwrap_or_default(), font.clone(), color);
        image_size(painter, &galley, Raster::Plain).map_or(0.0, |s| s.y / ppp)
    };
    // A quad's extent out from the frame, its tick and its image: gl_text
    // truncates the anchor to a device pixel, which moves a left label up to
    // one device pixel further out, past the frame's own pixel.
    let reach = |device_px: f32, outward: f32| {
        if device_px > 0.0 {
            TICK_LENGTH + (device_px + outward) / ppp
        } else {
            0.0
        }
    };
    let ends = AxisEnds::of(ctx, area);
    // silx sets the x offset text in the title's band: the title clears it.
    let x_offset = offset_quad(ctx, &xticks.offset, ends.x_offset())
        .map_or(0.0, |(_, rect)| rect.bottom() - area.bottom());
    // A y offset text reaches out from its spine as far as from the frame.
    let offset_reach = |offset: &TickOffset, side: AxisSide| match side {
        AxisSide::Left => offset_quad(ctx, offset, ends.y_offset())
            .map_or(0.0, |(_, rect)| area.left() - rect.left()),
        AxisSide::Right => offset_quad(ctx, offset, ends.y2_offset())
            .map_or(0.0, |(_, rect)| rect.right() - area.right()),
    };
    let side_reach = |t: &Transform, side: AxisSide, label: Option<String>| {
        let ticks = axis_ticks(
            &t.y,
            y_tick_count(plot.y_max_ticks, area.height(), ppp, dpi),
            axis_length_in(area.height(), ppp, dpi),
        );
        AxisReach {
            ticks: match side {
                AxisSide::Left => reach(widest(&ticks.ticks, t), 2.0),
                AxisSide::Right => reach(widest(&ticks.ticks, t), 0.0),
            },
            title: title(label),
            offset: offset_reach(&ticks.offset, side),
        }
    };
    AxisText {
        bottom: AxisReach {
            ticks: reach(tallest, 0.0).max(x_offset),
            title: title(plot.displayed_x_label()),
            offset: 0.0,
        },
        left: AxisReach {
            ticks: reach(widest(&yticks.ticks, &t), 2.0),
            title: title(plot.displayed_y_label()),
            offset: offset_reach(&yticks.offset, AxisSide::Left),
        },
        right: if plot.has_right_axis() {
            let t2 = plot.transform_y2_fitted(area);
            side_reach(&t2, AxisSide::Right, plot.displayed_y2_label())
        } else {
            AxisReach::default()
        },
        extra: (0..plot.extra.len())
            .map(|i| {
                let ax = &plot.extra[i];
                plot.transform_extra_fitted(i, area)
                    .map_or_else(AxisReach::default, |te| {
                        side_reach(&te, ax.side, ax.label.clone())
                    })
            })
            .collect(),
    }
}

/// Draw the frame, ticks, and tick labels around the data area. The grid is
/// drawn separately by [`draw_grid_with_x_tick_mode`], which the caller paints
/// under the plot items (silx draws it in the frame layer, below the items).
///
/// `x_max_ticks` / `y_max_ticks` cap the number of major ticks on each axis.
/// `None` adapts the count to the axis's pixel size (silx `niceNumbersAdaptative`,
/// ~1.3 labels per inch) rather than a fixed default.
pub fn draw_axes(
    painter: &Painter,
    t: &Transform,
    style: &Style,
    x_max_ticks: Option<usize>,
    y_max_ticks: Option<usize>,
) {
    draw_axes_with_x_tick_mode(
        painter,
        t,
        style,
        x_max_ticks,
        y_max_ticks,
        TickMode::Numeric,
        TimeZone::Utc,
        0.0,
    );
}

/// Greedy tick-label culling along one axis: [`admit`](Self::admit) keeps a
/// label whose pixel span clears the last kept label by [`GAP`](Self::GAP) and
/// drops it otherwise. Tick positions arrive monotonically (ascending or
/// descending pixels), so checking only the last kept span suffices. Tick
/// *marks* are never culled — only their text — so a plot too small for every
/// label sheds labels instead of overlapping them (the adaptive density counts
/// labels per inch but never measures label extent, so at small sizes its
/// minimum of 2 ticks can still collide).
#[derive(Default)]
struct LabelCull {
    last: Option<(f32, f32)>,
}

impl LabelCull {
    /// Minimum clear pixels between adjacent labels.
    const GAP: f32 = 3.0;

    fn admit(&mut self, lo: f32, hi: f32) -> bool {
        let fits = match self.last {
            None => true,
            Some((kept_lo, kept_hi)) => lo > kept_hi + Self::GAP || hi < kept_lo - Self::GAP,
        };
        if fits {
            self.last = Some((lo, hi));
        }
        fits
    }
}

/// Major ticks of one axis: data value and label.
type TickList = Vec<(f64, String)>;

/// silx lays the ticks out between the two frame lines, not the data edges:
/// `margins.left - 0.5` to `width - margins.right + 0.5` device px
/// (GLPlotFrame.py:907-913), one device px longer than the data area. Both the
/// tick count (`_PlotAxis.py:452`) and the tick positions use that span. Returns
/// its `(start, length)` in logical px for an area edge `lo` and length `len`.
fn tick_span(lo: f32, len: f32, ppp: f32) -> (f32, f32) {
    (lo - 0.5 / ppp, len + 1.0 / ppp)
}

/// Logical x of the tick for data value `v`, mapped onto [`tick_span`].
fn tick_x(t: &Transform, v: f64, ppp: f32) -> f32 {
    let a = t.area;
    let frac = (t.data_to_pixel(v, t.y.min).x - a.left()) / a.width();
    let (lo, len) = tick_span(a.left(), a.width(), ppp);
    lo + frac * len
}

/// Logical y of the tick for data value `v`, mapped onto [`tick_span`].
fn tick_y(t: &Transform, v: f64, ppp: f32) -> f32 {
    let a = t.area;
    let frac = (t.data_to_pixel(t.x.min, v).y - a.top()) / a.height();
    let (lo, len) = tick_span(a.top(), a.height(), ppp);
    lo + frac * len
}

/// Axis length in inches over [`tick_span`] — silx `axisLengthInches`
/// (`_PlotFrameCore.py:398`), at the same logical dpi as [`adaptive_n_ticks`].
fn axis_length_in(len: f32, ppp: f32, dpi: f32) -> f64 {
    f64::from(tick_span(0.0, len, ppp).1) / f64::from(dpi)
}

/// The vertical tick count shared by the left, y2 and extra axes: the user cap,
/// else silx's length-adaptive count (`_PlotAxis.py:452-461`) over the
/// [`tick_span`] length.
fn y_tick_count(y_max_ticks: Option<usize>, height: f32, ppp: f32, dpi: f32) -> usize {
    y_max_ticks.unwrap_or_else(|| adaptive_n_ticks(f64::from(tick_span(0.0, height, ppp).1), dpi))
}

/// The major tick lists `(x, y)` of both axes, shared by the grid and the axes
/// so both always sit on the same ticks, at the pixels per point and DPI of
/// `ctx`.
fn axis_tick_lists(
    t: &Transform,
    x_max_ticks: Option<usize>,
    y_max_ticks: Option<usize>,
    x_tick_mode: TickMode,
    x_time_zone: TimeZone,
    x_time_offset: f64,
    ctx: &egui::Context,
) -> (AxisTicks, AxisTicks) {
    let area = t.area;
    let (ppp, dpi) = (ctx.pixels_per_point(), dots_per_inch(ctx));
    // With no explicit cap, the tick count adapts to each axis's logical length
    // (silx `_PlotAxis.py:452-461`): 1.3 labels per inch, no dpr factor.
    let x_ticks_n = x_max_ticks.unwrap_or_else(|| {
        let len_px = f64::from(tick_span(0.0, area.width(), ppp).1);
        // silx reduces the time axis to 1.0 label/inch (from 1.3) in the
        // microseconds regime — span <= ~2 s so `bestUnit == MICRO_SECONDS` —
        // before `calcTicksAdaptive` (`GLPlotFrame.py:451-457`). Only when the
        // TimeSeries-on-linear path is actually taken (a log axis falls back to
        // numeric decades). `time_offset` cancels in the span difference.
        if x_tick_mode == TickMode::TimeSeries
            && t.x.scale == Scale::Linear
            && dtime_ticks::best_unit((t.x.max - t.x.min).abs()).1
                == dtime_ticks::DtUnit::MicroSeconds
        {
            adaptive_n_ticks_density(len_px, TICK_LABELS_PER_INCH_MICROSECONDS, dpi)
        } else {
            adaptive_n_ticks(len_px, dpi)
        }
    });
    let y_ticks_n = y_tick_count(y_max_ticks, area.height(), ppp, dpi);
    let xticks = axis_ticks_with_mode(
        &t.x,
        x_ticks_n,
        axis_length_in(area.width(), ppp, dpi),
        x_tick_mode,
        x_time_zone,
        x_time_offset,
    );
    let yticks = axis_ticks_with_mode(
        &t.y,
        y_ticks_n,
        axis_length_in(area.height(), ppp, dpi),
        TickMode::Numeric,
        TimeZone::Utc,
        0.0,
    );
    (xticks, yticks)
}

/// GL rasterises vertices snapped to 1/256 of a device pixel.
fn gl_subpixel(c: f32) -> f32 {
    (c * 256.0).round() / 256.0
}

/// Device pixels `(first, count)` lit by a GL vertical line of `width` device px
/// centred on device `c`: pixel centres in `[c - w/2, c + w/2)` qualify, so a
/// one-pixel line exactly on a boundary `X` lights column `X - 1`.
fn vline_span(c: f32, width: f32) -> (f32, f32) {
    let c = gl_subpixel(c);
    let first = (c - 0.5 * width - 0.5).ceil();
    let last = (c + 0.5 * width - 0.5).ceil() - 1.0;
    (first, (last - first + 1.0).max(1.0))
}

/// The horizontal counterpart in screen coordinates (y down). GL's window y is
/// flipped, so the interval is `(c - w/2, c + w/2]`: a one-pixel line exactly on
/// boundary `Y` lights row `Y`.
fn hline_span(c: f32, width: f32) -> (f32, f32) {
    let c = gl_subpixel(c);
    let first = (c - 0.5 * width - 0.5).floor() + 1.0;
    let last = (c + 0.5 * width - 0.5).floor();
    (first, (last - first + 1.0).max(1.0))
}

/// Logical `(centre, width)` of the pixel-aligned strip a span covers.
fn span_stroke((first, count): (f32, f32), ppp: f32) -> (f32, f32) {
    ((first + 0.5 * count) / ppp, count / ppp)
}

/// Centre of the device pixel a one-pixel GL vertical line at logical `v` lights.
fn vline_pos(v: f32, ppp: f32) -> f32 {
    span_stroke(vline_span(v * ppp, 1.0), ppp).0
}

/// Centre of the device pixel a one-pixel GL horizontal line at logical `v`
/// lights.
fn hline_pos(v: f32, ppp: f32) -> f32 {
    span_stroke(hline_span(v * ppp, 1.0), ppp).0
}

/// Draw the grid lines on the major ticks of [`draw_axes_with_x_tick_mode`],
/// whatever grid `grid_mode` asks for: silx's OpenGL backend turns "major" and
/// "both" into `GRID_MAIN_TICKS` (BackendOpenGL.py:1627-1629,
/// GLPlotFrame.py:292-315), the labelled ticks. It paints the grid in the frame
/// layer, under the plot items, so call this before the image/curve callbacks.
#[allow(clippy::too_many_arguments)]
pub fn draw_grid_with_x_tick_mode(
    painter: &Painter,
    t: &Transform,
    style: &Style,
    grid_mode: GraphGrid,
    x_max_ticks: Option<usize>,
    y_max_ticks: Option<usize>,
    x_tick_mode: TickMode,
    x_time_zone: TimeZone,
    x_time_offset: f64,
) {
    let area = t.area;
    // Grid lines belong to the data layer: clipped to the data area, so a line
    // on the frame edge does not bleed past it.
    let painter = &painter.with_clip_rect(area);
    let ppp = painter.ctx().pixels_per_point();
    let grid = Stroke::new(1.0 / ppp, style.grid);
    let (xticks, yticks) = axis_tick_lists(
        t,
        x_max_ticks,
        y_max_ticks,
        x_tick_mode,
        x_time_zone,
        x_time_offset,
        painter.ctx(),
    );
    if grid_mode.major() {
        // Grid lines first, so the frame and ticks sit on top of them.
        // A tick on the data-area edge has its grid line on the frame, outside
        // the viewport (silx draws it there, so nothing shows inside).
        for (xv, _) in xticks
            .ticks
            .iter()
            .filter(|(v, _)| *v > t.x.min && *v < t.x.max)
        {
            let px = tick_x(t, *xv, ppp);
            painter.vline(vline_pos(px, ppp), area.y_range(), grid);
        }
        for (yv, _) in yticks
            .ticks
            .iter()
            .filter(|(v, _)| *v > t.y.min && *v < t.y.max)
        {
            let py = tick_y(t, *yv, ppp);
            painter.hline(area.x_range(), hline_pos(py, ppp), grid);
        }
    }
}

/// As [`draw_axes`] but honoring the X-axis [`TickMode`]: with
/// [`TickMode::TimeSeries`] the X tick positions and labels are produced by
/// [`dtime_ticks`] (epoch-seconds data values) laid out in `x_time_zone`'s
/// wall-clock calendar, mirroring silx's `NiceDateLocator` time-axis path
/// (`backends/BackendMatplotlib.py:153-242`). silx supports the time-series
/// mode on the X axis only, so the Y axis always uses numeric ticks. The
/// default `Numeric` + [`TimeZone::Utc`] matches [`draw_axes`] exactly.
#[allow(clippy::too_many_arguments)]
pub fn draw_axes_with_x_tick_mode(
    painter: &Painter,
    t: &Transform,
    style: &Style,
    x_max_ticks: Option<usize>,
    y_max_ticks: Option<usize>,
    x_tick_mode: TickMode,
    x_time_zone: TimeZone,
    x_time_offset: f64,
) {
    let area = t.area;
    let ppp = painter.ctx().pixels_per_point();
    let axis = Stroke::new(1.0 / ppp, style.axis);
    let font = plot_font::text_font(painter.ctx());
    let tick_len = TICK_LENGTH;

    let (xticks, yticks) = axis_tick_lists(
        t,
        x_max_ticks,
        y_max_ticks,
        x_tick_mode,
        x_time_zone,
        x_time_offset,
        painter.ctx(),
    );

    // silx strokes the frame on the boundary just outside the data viewport
    // (GLPlotFrame.py:907-913), never over the outermost data pixels.
    painter.rect_stroke(
        area.expand(axis.width),
        egui::CornerRadius::ZERO,
        axis,
        egui::StrokeKind::Inside,
    );

    // X ticks + labels below the bottom edge.
    for (xv, _) in &xticks.ticks {
        let mark_x = vline_pos(tick_x(t, *xv, ppp), ppp);
        painter.line_segment(
            [
                pos2(mark_x, area.bottom() + axis.width),
                pos2(mark_x, area.bottom() + axis.width - tick_len),
            ],
            axis,
        );
    }
    for (px, galley) in kept_labels(painter, &xticks.ticks, &font, style.text, true, |v| {
        tick_x(t, v, ppp)
    }) {
        gl_text(
            painter,
            galley,
            pos2(px, area.bottom() + tick_len),
            (HAlign::Center, VAlign::Top),
            Raster::Math,
            style.text,
        );
    }
    // Unlabeled (log sub-)ticks are half length.
    for xv in minor_ticks(&t.x) {
        let mark_x = vline_pos(tick_x(t, xv, ppp), ppp);
        painter.line_segment(
            [
                pos2(mark_x, area.bottom() + axis.width),
                pos2(mark_x, area.bottom() + axis.width - 0.5 * tick_len),
            ],
            axis,
        );
    }
    for yv in minor_ticks(&t.y) {
        let mark_y = hline_pos(tick_y(t, yv, ppp), ppp);
        painter.line_segment(
            [
                pos2(area.left() - axis.width, mark_y),
                pos2(area.left() - axis.width + 0.5 * tick_len, mark_y),
            ],
            axis,
        );
    }
    // Y ticks + labels left of the left edge.
    for (yv, _) in &yticks.ticks {
        let mark_y = hline_pos(tick_y(t, *yv, ppp), ppp);
        painter.line_segment(
            [
                pos2(area.left() - axis.width, mark_y),
                pos2(area.left() - axis.width + tick_len, mark_y),
            ],
            axis,
        );
    }
    for (py, galley) in kept_labels(painter, &yticks.ticks, &font, style.text, false, |v| {
        tick_y(t, v, ppp)
    }) {
        gl_text(
            painter,
            galley,
            pos2(area.left() - axis.width - tick_len, py),
            (HAlign::Right, VAlign::Center),
            Raster::Math,
            style.text,
        );
    }
    let ends = AxisEnds::of(painter.ctx(), area);
    draw_offset_text(painter, &xticks.offset, ends.x_offset(), style.text);
    draw_offset_text(painter, &yticks.offset, ends.y_offset(), style.text);
}

/// silx's axis ends in device pixels (`GLPlotFrame._buildVerticesAndLabels`):
/// the frame lines' centres, the plot text size, and where the y and y2
/// offset texts sit, `4 * dpr + font / 2` above the top line.
struct AxisEnds {
    left: f32,
    right: f32,
    bottom: f32,
    above_top: f32,
    font_px: f32,
}

/// Where an offset text goes: its anchor in device pixels and its alignment.
type OffsetAnchor = (Pos2, (HAlign, VAlign));

impl AxisEnds {
    /// The x offset text: under the labels at the right end.
    fn x_offset(&self) -> OffsetAnchor {
        (
            pos2(self.right, self.bottom + 1.2 * self.font_px),
            (HAlign::Right, VAlign::Top),
        )
    }

    /// The y offset text: above the top-left corner.
    fn y_offset(&self) -> OffsetAnchor {
        (
            pos2(self.left, self.above_top),
            (HAlign::Right, VAlign::Bottom),
        )
    }

    /// The y2 offset text: above the top-right corner.
    fn y2_offset(&self) -> OffsetAnchor {
        (
            pos2(self.right, self.above_top),
            (HAlign::Left, VAlign::Bottom),
        )
    }

    fn of(ctx: &egui::Context, area: Rect) -> Self {
        let ppp = ctx.pixels_per_point();
        let font_px = plot_font::text_px(dots_per_inch(ctx)) * ppp;
        Self {
            left: area.left() * ppp - 0.5,
            right: area.right() * ppp + 0.5,
            bottom: area.bottom() * ppp + 0.5,
            above_top: area.top() * ppp - 0.5 - 4.0 * ppp - font_px / 2.0,
            font_px,
        }
    }
}

/// An axis' [`TickOffset`] as silx sets its order&offset text: in a bold
/// font 1.1 times the labels' (`_PlotAxis._orderAndOffsetFont`), its quad
/// set by the alignment on `int(anchor)`. The image and its logical rect.
fn offset_quad(
    ctx: &egui::Context,
    offset: &TickOffset,
    (anchor, align): OffsetAnchor,
) -> Option<(std::sync::Arc<plot_font::GlyphImage>, Rect)> {
    let text = offset.text();
    if text.is_empty() {
        return None;
    }
    let ppp = ctx.pixels_per_point();
    let em = 1.1 * plot_font::text_px(dots_per_inch(ctx)) * ppp;
    let image = plot_font::math_image(&text, em, dots_per_inch(ctx))?;
    let size = vec2(image.width as f32, image.height as f32);
    let rect = Rect::from_min_size(quad_corner(anchor, align, size) / ppp, size / ppp);
    Some((image, rect))
}

fn draw_offset_text(painter: &Painter, offset: &TickOffset, at: OffsetAnchor, color: Color32) {
    let ctx = painter.ctx();
    let Some((image, rect)) = offset_quad(ctx, offset, at) else {
        return;
    };
    let plain: String = offset.text().iter().map(|m| m.c).collect();
    let uv = [
        pos2(0.0, 0.0),
        pos2(1.0, 0.0),
        pos2(1.0, 1.0),
        pos2(0.0, 1.0),
    ];
    paint_coverage(painter, &image, &plain, rect, uv, color);
    #[cfg(test)]
    record_offset(ctx, plain, rect);
}

/// Draw the secondary right (y2) axis: tick marks and value labels just outside
/// the right edge of the data area. `t` is the y2 transform (shared X, y2 as Y);
/// no grid lines are drawn, to keep the right axis from cluttering the data area
/// (`doc/design.md` §13 A5).
pub fn draw_y2_ticks(painter: &Painter, t: &Transform, style: &Style, y_max_ticks: Option<usize>) {
    let area = t.area;
    let ppp = painter.ctx().pixels_per_point();
    let dpi = dots_per_inch(painter.ctx());
    let axis = Stroke::new(1.0 / ppp, style.axis);
    let font = plot_font::text_font(painter.ctx());
    let tick_len = TICK_LENGTH;

    for yv in minor_ticks(&t.y) {
        let mark_y = hline_pos(tick_y(t, yv, ppp), ppp);
        painter.line_segment(
            [
                pos2(area.right() + axis.width, mark_y),
                pos2(area.right() + axis.width - 0.5 * tick_len, mark_y),
            ],
            axis,
        );
    }
    let ticks = axis_ticks(
        &t.y,
        y_tick_count(y_max_ticks, area.height(), ppp, dpi),
        axis_length_in(area.height(), ppp, dpi),
    );
    for (yv, _) in &ticks.ticks {
        let mark_y = hline_pos(tick_y(t, *yv, ppp), ppp);
        painter.line_segment(
            [
                pos2(area.right() + axis.width, mark_y),
                pos2(area.right() + axis.width - tick_len, mark_y),
            ],
            axis,
        );
    }
    for (py, galley) in kept_labels(painter, &ticks.ticks, &font, style.text, false, |v| {
        tick_y(t, v, ppp)
    }) {
        gl_text(
            painter,
            galley,
            pos2(area.right() + tick_len, py),
            (HAlign::Left, VAlign::Center),
            Raster::Math,
            style.text,
        );
    }
    let ends = AxisEnds::of(painter.ctx(), area);
    draw_offset_text(painter, &ticks.offset, ends.y2_offset(), style.text);
}

/// Draw one extra (stacked) Y axis: a vertical spine at `baseline_x`, tick marks
/// and value labels extending outward on `side`, and the optional rotated axis
/// label centered at `label_x`. `t` is the axis' transform (shared X, the extra
/// axis as Y) and `baseline_x` / `label_x` come from the matching
/// [`ExtraAxisSlot`]. Like [`draw_y2_ticks`], no grid lines are drawn. The
/// multi-axis sibling of [`draw_y2_ticks`] (`doc/design.md` §13 A5 extension).
#[allow(clippy::too_many_arguments)]
pub fn draw_extra_y_ticks(
    painter: &Painter,
    t: &Transform,
    side: AxisSide,
    baseline_x: f32,
    label_x: f32,
    label: Option<&str>,
    style: &Style,
    y_max_ticks: Option<usize>,
) {
    let area = t.area;
    let ppp = painter.ctx().pixels_per_point();
    let dpi = dots_per_inch(painter.ctx());
    let axis = Stroke::new(1.0 / ppp, style.axis);
    let font = plot_font::text_font(painter.ctx());
    let tick_len = TICK_LENGTH;

    // Spine: the offset stacked axis has no plot-frame edge to sit on (unlike
    // y2, whose spine is the data-area frame), so draw one.
    painter.vline(vline_pos(baseline_x, ppp), area.y_range(), axis);

    let inward = match side {
        AxisSide::Right => -1.0,
        AxisSide::Left => 1.0,
    };
    for yv in minor_ticks(&t.y) {
        let mark_y = hline_pos(tick_y(t, yv, ppp), ppp);
        painter.line_segment(
            [
                pos2(baseline_x, mark_y),
                pos2(baseline_x + inward * 0.5 * tick_len, mark_y),
            ],
            axis,
        );
    }
    let mut cull = LabelCull::default();
    let ticks = axis_ticks(
        &t.y,
        y_tick_count(y_max_ticks, area.height(), ppp, dpi),
        axis_length_in(area.height(), ppp, dpi),
    );
    // Outward from the spine, as silx sets the y and y2 offset texts.
    let ends = AxisEnds::of(painter.ctx(), area);
    let (spine, outward) = match side {
        AxisSide::Right => (baseline_x * ppp + 0.5, HAlign::Left),
        AxisSide::Left => (baseline_x * ppp - 0.5, HAlign::Right),
    };
    draw_offset_text(
        painter,
        &ticks.offset,
        (pos2(spine, ends.above_top), (outward, VAlign::Bottom)),
        style.text,
    );
    for (yv, label) in ticks.ticks {
        let py = tick_y(t, yv, ppp);
        let mark_y = hline_pos(py, ppp);
        let galley = painter.layout_no_wrap(label, font.clone(), style.text);
        let size = galley.size();
        let keep = cull.admit(py - size.y * 0.5, py + size.y * 0.5);
        match side {
            AxisSide::Right => {
                painter.line_segment(
                    [
                        pos2(baseline_x, mark_y),
                        pos2(baseline_x - tick_len, mark_y),
                    ],
                    axis,
                );
                if keep {
                    gl_text(
                        painter,
                        galley,
                        pos2(baseline_x + tick_len, py),
                        (HAlign::Left, VAlign::Center),
                        Raster::Math,
                        style.text,
                    );
                }
            }
            AxisSide::Left => {
                painter.line_segment(
                    [
                        pos2(baseline_x, mark_y),
                        pos2(baseline_x + tick_len, mark_y),
                    ],
                    axis,
                );
                if keep {
                    gl_text(
                        painter,
                        galley,
                        pos2(baseline_x - tick_len, py),
                        (HAlign::Right, VAlign::Center),
                        Raster::Math,
                        style.text,
                    );
                }
            }
        }
    }

    if let Some(text) = label {
        draw_rotated_label(
            painter,
            pos2(label_x, area.center().y),
            VAlign::Center,
            text,
            plot_font::text_font(painter.ctx()),
            style.text,
            area.height(),
        );
    }
}

/// The title and axis-label strings to draw in the reserved gutters; any field
/// may be `None`.
#[derive(Clone, Copy, Default)]
pub struct Labels<'a> {
    /// Graph title, centered above the data area.
    pub title: Option<&'a str>,
    /// X-axis label, centered below the X tick labels.
    pub x: Option<&'a str>,
    /// Left Y-axis label, rotated at the far left.
    pub y: Option<&'a str>,
    /// Right (y2) Y-axis label, rotated at the far right (gated by `with_y2`).
    pub y2: Option<&'a str>,
}

/// Draw the graph title and axis labels in the gutters reserved by [`layout`].
/// `full` is the whole widget rect, `area` the data area; `with_y2` gates the
/// y2 label. Y labels are rotated a quarter turn (silx `setGraphYLabel`).
pub fn draw_labels(
    painter: &Painter,
    full: Rect,
    area: Rect,
    labels: &Labels,
    with_y2: bool,
    style: &Style,
) {
    let silx = TitleAnchors::silx(painter.ctx().pixels_per_point(), full, area);
    draw_titles(painter, full, area, labels, with_y2, style, silx);
}

/// [`draw_labels`] for the layout `req` asks for, with each axis title clear
/// of the tick labels `text` measured: at silx's place unless that comes
/// within [`TITLE_GAP`] of them, else just past them, and inside `full` when
/// the gutter holds both. A y or y2 title with extra axes stacked past it
/// sits just past its labels and offset text, where the stack counts it.
pub fn draw_labels_clearing(
    painter: &Painter,
    full: Rect,
    area: Rect,
    labels: &Labels,
    req: &ChromeRequest,
    style: &Style,
    text: &AxisText,
) {
    let silx = TitleAnchors::silx(painter.ctx().pixels_per_point(), full, area);
    let clear = TitleAnchors {
        x: area.bottom() + text.bottom.ticks + TITLE_GAP,
        y: area.left() - text.left.ticks - TITLE_GAP,
        y2: area.right() + text.right.ticks + TITLE_GAP,
    };
    let stacked = |side| req.extra.iter().any(|ax| ax.side == side);
    let anchors = TitleAnchors {
        x: silx
            .x
            .clamp(clear.x, (full.bottom() - text.bottom.title).max(clear.x)),
        y: if stacked(AxisSide::Left) {
            area.left() - text.left.band() - TITLE_GAP
        } else {
            silx.y
                .clamp((full.left() + text.left.title).min(clear.y), clear.y)
        },
        y2: if stacked(AxisSide::Right) {
            area.right() + text.right.band() + TITLE_GAP
        } else {
            silx.y2
                .clamp(clear.y2, (full.right() - text.right.title).max(clear.y2))
        },
    };
    draw_titles(painter, full, area, labels, req.y2, style, anchors);
}

/// Where the axis titles go: the x title's top, the y title's right edge and
/// the y2 title's left edge.
#[derive(Clone, Copy)]
struct TitleAnchors {
    x: f32,
    y: f32,
    y2: f32,
}

impl TitleAnchors {
    /// silx `_updateTitleOffset`: the X label hangs `bottom // 2` below the
    /// axis, the Y label's edge sits `3 * left // 4` left of it and the y2
    /// label's `3 * right // 4` right of it.
    fn silx(ppp: f32, full: Rect, area: Rect) -> Self {
        let x_label_offset = ((full.bottom() - area.bottom()) as i32).div_euclid(2) as f32;
        // The left axis runs half a device pixel outside the data area.
        let y_axis_x = area.left() - 0.5 / ppp;
        Self {
            x: area.bottom() + x_label_offset,
            y: y_axis_x + (-3 * (area.left() - full.left()) as i32).div_euclid(4) as f32,
            y2: area.right() + (3 * (full.right() - area.right()) as i32).div_euclid(4) as f32,
        }
    }
}

/// The graph title above the data area and the axis titles at `anchors`.
fn draw_titles(
    painter: &Painter,
    full: Rect,
    area: Rect,
    labels: &Labels,
    with_y2: bool,
    style: &Style,
    anchors: TitleAnchors,
) {
    let title_font = plot_font::text_font(painter.ctx());
    let label_font = plot_font::text_font(painter.ctx());

    // A label longer than its gutter run is elided with '…' rather than drawn
    // full length: centered on the data area, an overlong title or axis label
    // would otherwise hit the widget clip rect mid-glyph on a narrow plot (and
    // run under the colorbar / y2 gutters before that).
    let h_max = 2.0 * (area.center().x - full.left()).min(full.right() - area.center().x);
    if let Some(t) = labels.title {
        let galley = elided_singleline(painter, t, title_font, style.text, h_max);
        gl_text(
            painter,
            galley,
            pos2(area.center().x, area.top() - 5.0),
            (HAlign::Center, VAlign::Bottom),
            Raster::Plain,
            style.text,
        );
    }
    let TitleAnchors {
        x: x_label_y,
        y: y_label_x,
        y2: y2_label_x,
    } = anchors;
    if let Some(t) = labels.x {
        let galley = elided_singleline(painter, t, label_font.clone(), style.text, h_max);
        gl_text(
            painter,
            galley,
            pos2(area.center().x, x_label_y),
            (HAlign::Center, VAlign::Top),
            Raster::Plain,
            style.text,
        );
    }
    // Left Y label: rotate a quarter turn counter-clockwise (reads bottom→top),
    // centered in the left gutter strip.
    let v_max = 2.0 * (area.center().y - full.top()).min(full.bottom() - area.center().y);
    if let Some(t) = labels.y {
        draw_rotated_label(
            painter,
            pos2(y_label_x, area.center().y),
            VAlign::Bottom,
            t,
            label_font.clone(),
            style.text,
            v_max,
        );
    }
    // Right y2 label: rotate a quarter turn clockwise (reads top→bottom),
    // centered in the right gutter strip.
    if with_y2 && let Some(t) = labels.y2 {
        draw_rotated_label(
            painter,
            pos2(y2_label_x, area.center().y),
            VAlign::Top,
            t,
            label_font,
            style.text,
            v_max,
        );
    }
}

/// Draw `text` as silx's rotated axis title: a `Text2D` with `ROTATE_270`,
/// centre aligned along the text and `valign` across it (left axis `Bottom`:
/// the quad ends on `int(anchor.x)`; y2 axis `Top`: it starts there). The
/// [`TextImage`] rotated by 270° maps image column `c` to screen
/// `y = int(anchor.y) + ceil(w / 2) - c` and image row `r` to
/// `x = quad_left + r` (`GLText.getVertices`).
fn draw_rotated_label(
    painter: &Painter,
    anchor: Pos2,
    valign: VAlign,
    text: &str,
    font: FontId,
    color: Color32,
    max_len: f32,
) {
    let galley = elided_singleline(painter, text, font, color, max_len);
    let ppp = painter.ctx().pixels_per_point();
    let Some(image) = TextImage::of(painter, &galley, Raster::Plain) else {
        return;
    };
    let across = match valign {
        VAlign::Top => 0.0,
        VAlign::Center => (-image.height / 2.0).floor(),
        VAlign::Bottom => -image.height,
    };
    let quad_left = (anchor.x * ppp).trunc() + across;
    let quad_bottom = (anchor.y * ppp).trunc() + (image.width / 2.0).ceil();
    if let Some(glyphs) = &image.raster {
        // Image row r is screen x = quad_left + r, column c screen y =
        // quad_bottom - c.
        let rect = Rect::from_min_max(
            pos2(quad_left, quad_bottom - image.width),
            pos2(quad_left + image.height, quad_bottom),
        );
        let rect = Rect::from_min_max(rect.min / ppp, rect.max / ppp);
        let uv = [
            pos2(1.0, 0.0),
            pos2(1.0, 1.0),
            pos2(0.0, 1.0),
            pos2(0.0, 0.0),
        ];
        paint_coverage(painter, glyphs, galley.text(), rect, uv, color);
        #[cfg(test)]
        record_text(
            painter.ctx(),
            TextShape::new(
                pos2(
                    quad_left - (image.glyph_baseline * ppp - image.to_baseline),
                    quad_bottom + image.ink_x0 * ppp - 1.0,
                ) / ppp,
                galley,
                color,
            )
            .with_angle(-std::f32::consts::FRAC_PI_2),
        );
        return;
    }
    // Galley point (gx, gy) lands on screen (pos.x + gy, pos.y - gx).
    let pos = pos2(
        quad_left - (image.glyph_baseline * ppp - image.to_baseline),
        quad_bottom + image.ink_x0 * ppp - 1.0,
    ) / ppp;
    painter.add(egui::Shape::Text(
        TextShape::new(pos, galley, color).with_angle(-std::f32::consts::FRAC_PI_2),
    ));
}

/// Horizontal alignment of a [`gl_text`] quad on its anchor (silx `GLText`).
#[derive(Clone, Copy)]
enum HAlign {
    Left,
    Center,
    Right,
}

/// Vertical alignment of a [`gl_text`] quad on its anchor (silx `GLText`).
#[derive(Clone, Copy)]
enum VAlign {
    Top,
    Center,
    Bottom,
}

/// The image silx's `rasterMathText` makes of a text, in device pixels: the
/// ink with one blank column either side and the rows cropped one below the
/// last ink row, the baseline [`plot_font::text_rows`] below the top.
struct TextImage {
    width: f32,
    height: f32,
    to_baseline: f32,
    /// Columns left of the ink in the image.
    ink_x: f32,
    /// Ink left edge and glyph baseline in the galley's own logical units.
    ink_x0: f32,
    glyph_baseline: f32,
    /// silx's hinted raster of the text; `None` for a character it cannot set.
    raster: Option<std::sync::Arc<plot_font::GlyphImage>>,
}

impl TextImage {
    fn of(painter: &Painter, galley: &egui::Galley, raster: Raster) -> Option<Self> {
        let ppp = painter.ctx().pixels_per_point();
        let dpi = dots_per_inch(painter.ctx());
        let mut ink: Option<(f32, f32)> = None;
        let mut glyph_baseline = 0.0;
        for glyph in galley.rows.iter().flat_map(|r| r.row.glyphs.iter()) {
            if glyph.uv_rect.is_nothing() {
                continue;
            }
            glyph_baseline = glyph.pos.y;
            let x0 = glyph.pos.x + glyph.uv_rect.offset.x;
            let x1 = x0 + glyph.uv_rect.size.x;
            ink = Some(match ink {
                None => (x0, x1),
                Some((a, b)) => (a.min(x0), b.max(x1)),
            });
        }
        let (ink_x0, ink_x1) = ink?;
        let em = galley
            .job
            .sections
            .first()
            .map_or(0.0, |s| s.format.font_id.size)
            * ppp;
        let rows = plot_font::text_rows(raster, galley.text(), em, dpi);
        let to_baseline = rows.baseline.round();
        let columns = plot_font::text_columns(raster, galley.text(), em, dpi).unwrap_or(
            plot_font::TextColumns {
                width: ((ink_x1 - ink_x0) * ppp + 1e-3).round() + 2.0,
                ink_x: 1.0,
            },
        );
        let glyphs = plot_font::glyph_image(
            raster,
            galley.text(),
            em,
            dpi,
            (0.0, f64::from(rows.baseline)),
        );
        let (width, height, ink_x) = glyphs.as_ref().map_or(
            (
                columns.width,
                (rows.bottom - 1e-3).ceil() + 1.0,
                columns.ink_x,
            ),
            |g| (g.width as f32, g.height as f32, g.ink_x as f32),
        );
        Some(Self {
            width,
            ink_x,
            height,
            to_baseline,
            ink_x0,
            glyph_baseline,
            raster: glyphs,
        })
    }

    /// Draw the text with the image's top-left, inset by `pad` device pixels,
    /// at `quad_min` (logical): silx's hinted coverage as a texture, or the
    /// galley where the font lacks a character.
    fn paint(
        &self,
        painter: &Painter,
        quad_min: Pos2,
        pad: f32,
        galley: std::sync::Arc<egui::Galley>,
        color: Color32,
    ) {
        let ppp = painter.ctx().pixels_per_point();
        match &self.raster {
            Some(image) => {
                let rect = Rect::from_min_size(
                    quad_min + egui::Vec2::splat(pad / ppp),
                    vec2(self.width, self.height) / ppp,
                );
                let uv = [
                    pos2(0.0, 0.0),
                    pos2(1.0, 0.0),
                    pos2(1.0, 1.0),
                    pos2(0.0, 1.0),
                ];
                paint_coverage(painter, image, galley.text(), rect, uv, color);
                #[cfg(test)]
                record_text(
                    painter.ctx(),
                    TextShape::new(self.galley_origin(quad_min, pad, ppp), galley, color),
                );
            }
            None => {
                painter.galley(self.galley_origin(quad_min, pad, ppp), galley, color);
            }
        }
    }

    /// Where the galley is drawn so the image's top-left, inset by `pad`
    /// device pixels, is `quad_min` (logical).
    fn galley_origin(&self, quad_min: Pos2, pad: f32, ppp: f32) -> Pos2 {
        quad_min
            + vec2(
                (pad + self.ink_x) / ppp - self.ink_x0,
                (pad + self.to_baseline) / ppp - self.glyph_baseline,
            )
    }
}

/// Draw `galley` as silx's `Text2D` quad does: the [`TextImage`] goes on
/// `int(anchor)` by `getVertices` (left 0, right `-w`, centre `-w // 2`; top 0,
/// bottom `-h`, centre `-h // 2`). Every horizontal plot text (title, tick
/// labels, axis label) goes through here, so the 1 px of padding is the one
/// rule rather than a shift per text.
fn gl_text(
    painter: &Painter,
    galley: std::sync::Arc<egui::Galley>,
    anchor: Pos2,
    align: (HAlign, VAlign),
    raster: Raster,
    color: Color32,
) {
    let ppp = painter.ctx().pixels_per_point();
    let Some(image) = TextImage::of(painter, &galley, raster) else {
        return;
    };
    let size = vec2(image.width, image.height);
    let quad_min = quad_corner(anchor * ppp, align, size) / ppp;
    image.paint(painter, quad_min, 0.0, galley, color);
}

/// The top-left of a `size` quad silx's `Text2D.getVertices` sets by `align`
/// on `int(anchor)`, in device pixels.
fn quad_corner(anchor: Pos2, align: (HAlign, VAlign), size: Vec2) -> Pos2 {
    let left = match align.0 {
        HAlign::Left => 0.0,
        HAlign::Center => (-size.x / 2.0).floor(),
        HAlign::Right => -size.x,
    };
    let top = match align.1 {
        VAlign::Top => 0.0,
        VAlign::Center => (-size.y / 2.0).floor(),
        VAlign::Bottom => -size.y,
    };
    pos2(anchor.x.trunc() + left, anchor.y.trunc() + top)
}

/// The text a pass painted as textures, as the shape the galley path would
/// have drawn, for tests to read where the ink landed.
#[cfg(test)]
fn record_text(ctx: &egui::Context, shape: TextShape) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let log =
            d.get_temp_mut_or_default::<(u64, Vec<TextShape>)>(egui::Id::unique("painted-text"));
        if log.0 != pass {
            *log = (pass, Vec::new());
        }
        log.1.push(shape);
    });
}

/// The offset texts a pass painted, with their quads.
#[cfg(test)]
fn record_offset(ctx: &egui::Context, text: String, rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let log = d.get_temp_mut_or_default::<(u64, Vec<(String, Rect)>)>(egui::Id::unique(
            "painted-offsets",
        ));
        if log.0 != pass {
            *log = (pass, Vec::new());
        }
        log.1.push((text, rect));
    });
}

/// The offset texts the last pass of `ctx` painted, with their quads.
#[cfg(test)]
pub(crate) fn painted_offsets(ctx: &egui::Context) -> Vec<(String, Rect)> {
    ctx.data(|d| {
        d.get_temp::<(u64, Vec<(String, Rect)>)>(egui::Id::unique("painted-offsets"))
            .map(|l| l.1)
            .unwrap_or_default()
    })
}

/// The texts the last pass of `ctx` painted as textures.
#[cfg(test)]
pub(crate) fn painted_texts(ctx: &egui::Context) -> Vec<TextShape> {
    ctx.data(|d| {
        d.get_temp::<(u64, Vec<TextShape>)>(egui::Id::unique("painted-text"))
            .map(|l| l.1)
            .unwrap_or_default()
    })
}

/// `image` as a texture over `rect`, its corners (top-left, top-right,
/// bottom-right, bottom-left of the screen quad) at `uv`, tinted by `color`.
/// The textures are kept per text in the context; the cache is dropped when it
/// outgrows a few hundred labels.
fn paint_coverage(
    painter: &Painter,
    image: &plot_font::GlyphImage,
    text: &str,
    rect: Rect,
    uv: [Pos2; 4],
    color: Color32,
) {
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    type Cache = HashMap<u64, egui::TextureHandle>;
    let ctx = painter.ctx();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    (image.width, image.height, image.coverage.len()).hash(&mut hasher);
    image.coverage.hash(&mut hasher);
    let key = hasher.finish();
    let cache_id = egui::Id::unique("rsplot-plot-text-textures");
    let cached = ctx.data(|d| {
        d.get_temp::<Cache>(cache_id)
            .and_then(|c| c.get(&key).cloned())
    });
    let texture = cached.unwrap_or_else(|| {
        let pixels = image
            .coverage
            .iter()
            .map(|&a| Color32::from_white_alpha(a))
            .collect();
        let handle = ctx.load_texture(
            "plot-text",
            egui::ColorImage::new([image.width, image.height], pixels),
            egui::TextureOptions::NEAREST,
        );
        ctx.data_mut(|d| {
            let cache = d.get_temp_mut_or_default::<Cache>(cache_id);
            if cache.len() > 512 {
                cache.clear();
            }
            cache.insert(key, handle.clone());
        });
        handle
    });
    let texture = texture.id();
    let mut mesh = egui::Mesh::with_texture(texture);
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (pos, uv) in corners.into_iter().zip(uv) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// Lay out `text` on one line, elided with '…' so it never exceeds `max_w` —
/// the bound a gutter label gets from its run along the widget edge.
fn elided_singleline(
    painter: &Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(0.0));
    painter.layout_job(job)
}

/// Format a coordinate with decimals scaled to the visible span.
fn format_coord(v: f64, lo: f64, hi: f64) -> String {
    let span = (hi - lo).abs();
    let decimals = if span > 0.0 {
        (2.0 - span.log10().floor()).clamp(0.0, 6.0) as usize
    } else {
        3
    };
    format!("{v:.decimals$}")
}

/// Per-ROI drawing overrides supplied by the ROI manager. Keeps the geometry
/// [`Roi`] pure: color, name, selection, and outline styling live alongside it,
/// not inside it.
#[derive(Clone, Default)]
pub struct RoiAppearance<'a> {
    /// Outline/handle color; falls back to the chrome axis color when `None`
    /// (silx `RegionOfInterest.getColor`, default red applied by the manager).
    pub color: Option<Color32>,
    /// Optional name drawn as a small label near the ROI (silx
    /// `RegionOfInterest.getName`).
    pub name: Option<&'a str>,
    /// Whether this ROI is the highlighted/current one: drawn with a thicker
    /// outline (silx highlight style `linewidth=2` vs the default `1`).
    pub selected: bool,
    /// Whether the ROI is editable (silx `isEditable`); a range ROI hangs its
    /// name from a different marker then.
    pub editable: bool,
    /// Outline width in logical points; `None` uses the default (silx
    /// `RegionOfInterest.getLineWidth`). A `selected` ROI uses `max(width, 2)`
    /// (silx highlight `linewidth=2`).
    pub line_width: Option<f32>,
    /// Outline stroke style (silx `getLineStyle`). `None` is solid; a dashed or
    /// dotted style is emitted as manual dash segments.
    pub line_style: Option<LineStyle>,
    /// Color filling the gaps between dashes/dots of the outline (silx
    /// `getLineGapColor`). `None` leaves the gaps transparent; only visible on a
    /// dashed/dotted `line_style`.
    pub gap_color: Option<Color32>,
    /// Name label colour; `None` uses the ROI colour.
    pub label_color: Option<Color32>,
    /// Name label background; `None` draws none.
    pub label_background: Option<Color32>,
    /// Whether the ROI interior is filled with a translucent tint. `None` keeps
    /// the legacy faint fill; `Some(false)` draws no fill (silx `setFill(False)`).
    pub fill: Option<bool>,
}

/// Draw each region of interest honoring its per-ROI appearance: the resolved
/// color (`managed.color` or `default_color`), a name label, a thicker outline
/// when selected, and its line width / style / fill (silx
/// `RegionOfInterest`). `default_color` is the manager's color (silx
/// `RegionOfInterestManager.getColor`, default red) applied to ROIs without an
/// explicit override (`doc/design.md` §13 C3).
pub fn draw_rois(
    painter: &Painter,
    t: &Transform,
    rois: &[ManagedRoi],
    default_color: Color32,
    style: &Style,
) {
    draw_rois_from(painter, t.area.min, t, rois, default_color, style);
}

fn draw_rois_from(
    painter: &Painter,
    origin: Pos2,
    t: &Transform,
    rois: &[ManagedRoi],
    default_color: Color32,
    style: &Style,
) {
    for r in rois {
        // silx setVisible(False) hides the ROI's backing plot items
        // (_roi_base.py:479-489) — a hidden ROI is not drawn.
        if !r.visible {
            continue;
        }
        let appearance = roi_appearance(r, default_color);
        let mode = r.interaction_mode();
        // A non-editable ROI draws no handles (silx `__updateEditable`).
        let handles = if r.editable {
            displayed_handles(&r.roi, interaction::shown_handles(r))
        } else {
            Vec::new()
        };
        draw_roi_with_handles(
            painter,
            View { origin, t },
            &r.roi,
            &appearance,
            style,
            mode,
            Handles {
                shown: &handles,
                closed_ends: r.shows_closed_ends(),
            },
        );
    }
}

/// The handles to draw: `shown`, but none for a range (its lines are silx's
/// handles).
fn displayed_handles(roi: &Roi, shown: Vec<RoiHandle>) -> Vec<RoiHandle> {
    if matches!(roi, Roi::HRange { .. } | Roi::VRange { .. }) {
        return Vec::new();
    }
    shown
}

/// The handles of `roi` that silx gives another symbol than their kind's, as
/// `(index into [displayed_handles], symbol)`: a band's width handles are `"d"`
/// (`_band_roi.py:188-193`); an arc's weight handle is `"d"`, its three arc
/// handles `"o"` in PolarMode, and the start and end of a closed arc `"x"`
/// (`ArcROI._interactiveModeUpdated`, `_arc_roi.py:315-350`). Translation mode
/// shows `"+"` handles only.
fn handle_symbols(
    roi: &Roi,
    mode: Option<RoiInteractionMode>,
    closed_ends: bool,
) -> Vec<(usize, Symbol)> {
    match roi {
        Roi::Band { .. } => return vec![(2, Symbol::Diamond), (3, Symbol::Diamond)],
        Roi::Arc(_) if mode != Some(RoiInteractionMode::ArcTranslation) => {}
        _ => return Vec::new(),
    }
    // ThreePointMode lists its handles start, mid, end, weight; the other
    // layout is `Roi::handles`: mid, weight, start, end.
    let [start, mid, end, weight] = if mode == Some(RoiInteractionMode::ArcThreePoint) {
        [0, 1, 2, 3]
    } else {
        [2, 0, 3, 1]
    };
    let mut symbols = vec![(weight, Symbol::Diamond)];
    if mode == Some(RoiInteractionMode::ArcPolar) {
        symbols.push((mid, Symbol::Circle));
    }
    let ends = if closed_ends {
        Some(Symbol::Cross)
    } else {
        (mode == Some(RoiInteractionMode::ArcPolar)).then_some(Symbol::Circle)
    };
    if let Some(symbol) = ends {
        symbols.extend([(start, symbol), (end, symbol)]);
    }
    symbols
}

/// Resolve a [`ManagedRoi`]'s drawing overrides into a [`RoiAppearance`] (silx
/// `RegionOfInterest` → draw style): the color falls back to `default_color`
/// when the ROI has no override; an empty name becomes no label; width / style /
/// fill / selection pass through. The `selected`-thicker-outline rule lives in
/// [`draw_roi`], not here. Pure, so the resolution is unit-testable without a
/// `Painter`.
fn roi_appearance(managed: &ManagedRoi, default_color: Color32) -> RoiAppearance<'_> {
    RoiAppearance {
        color: Some(managed.color.unwrap_or(default_color)),
        name: (!managed.text().is_empty()).then_some(managed.text()),
        selected: managed.selected,
        editable: managed.editable,
        line_width: Some(managed.line_width),
        line_style: Some(managed.line_style.to_line_style()),
        gap_color: managed.gap_color,
        label_color: managed.label_color,
        label_background: managed.label_background,
        fill: Some(managed.fill),
    }
}

/// The four data-space corners of a band ROI (silx `BandGeometry.corners`):
/// `begin±offset, end±offset` with `offset = 0.5·width·normal`, `normal =
/// (-vy/len, vx/len)`. A zero-length band yields a degenerate quad at the point.
fn band_corners_data(begin: (f64, f64), end: (f64, f64), width: f64) -> [(f64, f64); 4] {
    let (vx, vy) = (end.0 - begin.0, end.1 - begin.1);
    let len = (vx * vx + vy * vy).sqrt();
    let n = if len == 0.0 {
        (0.0, 0.0)
    } else {
        (-vy / len, vx / len)
    };
    let off = (0.5 * width * n.0, 0.5 * width * n.1);
    [
        (begin.0 - off.0, begin.1 - off.1),
        (begin.0 + off.0, begin.1 + off.1),
        (end.0 + off.0, end.1 + off.1),
        (end.0 - off.0, end.1 - off.1),
    ]
}

/// Boundary polygon (data space) of an annular sector for drawing (silx
/// `ArcROI._createShapeFromGeometry`): the outer arc from `start` to `end`
/// followed by the inner arc back (or the center, when `inner_radius == 0`,
/// giving a "camembert" wedge). A full `2π` sweep yields the outer circle.
fn arc_outline(
    center: (f64, f64),
    inner_radius: f64,
    outer_radius: f64,
    start_angle: f64,
    end_angle: f64,
) -> Vec<(f64, f64)> {
    let sweep = end_angle - start_angle;
    // Match silx: at most ~100 angular samples, at least a couple.
    let steps = ((sweep.abs() / std::f64::consts::TAU * 100.0).ceil() as usize).clamp(2, 100);
    let at = |r: f64, a: f64| (center.0 + r * a.cos(), center.1 + r * a.sin());
    let mut pts = Vec::with_capacity(steps * 2 + 2);
    // Outer arc start -> end.
    for i in 0..=steps {
        let a = start_angle + sweep * (i as f64 / steps as f64);
        pts.push(at(outer_radius, a));
    }
    if inner_radius <= 0.0 {
        // Camembert wedge: close through the center.
        pts.push(center);
    } else {
        // Inner arc end -> start.
        for i in 0..=steps {
            let a = end_angle - sweep * (i as f64 / steps as f64);
            pts.push(at(inner_radius, a));
        }
    }
    pts
}

/// Draw the handles of a ROI of colour `color` as silx's handle markers: that
/// colour at half opacity (`_computeHandleColor`, `_roi_base.py:873-880`), the
/// default symbol size (`DEFAULT_PLOT_SYMBOL_SIZE`, `_config.py:137`): `"+"` for
/// translate/center handles and `"s"` for the others (`addHandle`,
/// `_roi_base.py:735-766`), except those listed in `overrides` as
/// `(index, symbol)`.
pub(crate) fn draw_handle_glyphs(
    painter: &Painter,
    t: &Transform,
    handles: &[RoiHandle],
    color: Color32,
    overrides: &[(usize, Symbol)],
) {
    let ppp = painter.ctx().pixels_per_point();
    let color = crate::core::color::with_alpha(color, 128);
    for (index, handle) in handles.iter().enumerate() {
        let symbol = overrides.iter().find(|(i, _)| *i == index).map_or(
            match handle.kind {
                HandleKind::Translate | HandleKind::Center => Symbol::Plus,
                HandleKind::Vertex | HandleKind::Edge => Symbol::Square,
            },
            |&(_, symbol)| symbol,
        );
        let p = snap_pos(overlay_px(painter, t, handle.pos[0], handle.pos[1]), ppp);
        draw_gl_marker_symbol(painter, p, symbol, HANDLE_SYMBOL_SIZE, color);
    }
}

/// silx `DEFAULT_PLOT_SYMBOL_SIZE`, in points.
const HANDLE_SYMBOL_SIZE: f32 = 6.0;

/// Draw one ROI honoring `appearance`: the override color recolors the outline,
/// fill, and handles; a selected ROI uses a thicker border (silx highlight
/// `linewidth=2`); and a non-empty name is drawn as a label near the ROI.
///
/// `mode` is the ROI's interaction mode (silx `InteractionModeMixIn`): a
/// [`RoiInteractionMode::BandUnbounded`] band draws as three view-spanning
/// parallel lines (silx UnboundedMode) instead of the bounded corner polygon;
/// every other mode (and `None`) draws the default geometry.
pub fn draw_roi(
    painter: &Painter,
    t: &Transform,
    roi: &Roi,
    appearance: &RoiAppearance,
    style: &Style,
    mode: Option<RoiInteractionMode>,
) {
    // An Arc in ThreePointMode shows its three control points (silx
    // `ArcROI._interactiveModeUpdated`).
    let three_point = (mode == Some(RoiInteractionMode::ArcThreePoint))
        .then(|| interaction::arc_three_point_handles(roi))
        .flatten();
    let shown = three_point.map_or_else(|| roi.handles(), |h| h.to_vec());
    let handles = displayed_handles(roi, shown);
    let view = View {
        origin: t.area.min,
        t,
    };
    let handles = Handles {
        shown: &handles,
        closed_ends: roi.is_closed_arc(),
    };
    draw_roi_with_handles(painter, view, roi, appearance, style, mode, handles);
}

/// A data transform and the top-left corner of the widget it is drawn in.
#[derive(Clone, Copy)]
struct View<'a> {
    origin: Pos2,
    t: &'a Transform,
}

/// The handle markers of one ROI.
struct Handles<'a> {
    shown: &'a [RoiHandle],
    /// See [`ManagedRoi::shows_closed_ends`].
    closed_ends: bool,
}

/// [`draw_roi`] with the handle set given by the caller (a [`ManagedRoi`]'s
/// mode-aware [`ManagedRoi::handles`]).
fn draw_roi_with_handles(
    painter: &Painter,
    view: View<'_>,
    roi: &Roi,
    appearance: &RoiAppearance,
    style: &Style,
    mode: Option<RoiInteractionMode>,
    handles: Handles<'_>,
) {
    let View { origin, t } = view;
    let color = appearance.color.unwrap_or(style.axis);
    // Base width from the appearance (silx default 1.0); a selected/current ROI
    // gets at least the silx highlight width 2.0.
    let base_width = appearance.line_width.unwrap_or(1.0);
    let width = if appearance.selected {
        base_width.max(2.0)
    } else {
        base_width
    };
    // Fill: `Some(false)` means no fill (silx `setFill(False)`); `Some(true)` and
    // the default both draw the translucent tint.
    let fill_enabled = appearance.fill.unwrap_or(true);
    let fill = fill_enabled.then(|| crate::core::color::with_alpha(color, 24));
    let line_style = appearance.line_style.clone().unwrap_or(LineStyle::Solid);
    // Gap fill color for dashed/dotted outlines (silx `getLineGapColor`); a
    // no-op on solid lines.
    let gap_color = appearance.gap_color;

    // Draw a closed outline through `path` honoring width and dash style; the
    // path is closed back to its first point before stroking.
    let outline = |mut path: Vec<Pos2>| {
        if let Some(&first) = path.first() {
            path.push(first);
            draw_styled_line(painter, path, color, width, &line_style, gap_color);
        }
    };

    match roi {
        Roi::Point { x, y } => {
            let p = overlay_px(painter, t, *x, *y);
            if let Some(fc) = fill {
                painter.circle_filled(p, 5.0, fc);
            }
            let width = points_to_px(width, dots_per_inch(painter.ctx()));
            painter.circle_stroke(p, 5.0, Stroke::new(width, color));
        }
        Roi::Cross { center } => {
            // Full-span cross-hairs through the center (silx CrossROI markers).
            let p = overlay_px(painter, t, center.0, center.1);
            let area = t.area;
            let clipped = painter.with_clip_rect(area.intersect(painter.clip_rect()));
            draw_styled_line(
                &clipped,
                vline_path(origin, area, p.x),
                color,
                width,
                &line_style,
                gap_color,
            );
            draw_styled_line(
                &clipped,
                hline_path(origin, area, p.y),
                color,
                width,
                &line_style,
                gap_color,
            );
        }
        Roi::Line { start, end } => {
            let a = overlay_px(painter, t, start.0, start.1);
            let b = overlay_px(painter, t, end.0, end.1);
            draw_styled_line(painter, vec![a, b], color, width, &line_style, gap_color);
        }
        // Single full-span horizontal/vertical line (silx Horizontal/VerticalLineROI).
        Roi::HLine { y } => {
            let area = t.area;
            let py = overlay_px(painter, t, t.x.min, *y).y;
            draw_styled_line(
                &painter.with_clip_rect(area.intersect(painter.clip_rect())),
                hline_path(origin, area, py),
                color,
                width,
                &line_style,
                gap_color,
            );
        }
        Roi::VLine { x } => {
            let area = t.area;
            let px = overlay_px(painter, t, *x, t.y.min).x;
            draw_styled_line(
                &painter.with_clip_rect(area.intersect(painter.clip_rect())),
                vline_path(origin, area, px),
                color,
                width,
                &line_style,
                gap_color,
            );
        }
        Roi::Polygon { vertices } if !vertices.is_empty() => {
            let pts: Vec<Pos2> = vertices
                .iter()
                .map(|&(x, y)| overlay_px(painter, t, x, y))
                .collect();
            if let Some(fc) = fill {
                fill_polygon(painter, &pts, fc);
            }
            outline(pts);
        }
        Roi::Polygon { .. } => {} // empty polygon, skip
        Roi::Circle { center, radius } => {
            // Center pixel and an X-axis perimeter pixel give the screen radius
            // (the transform may differ per axis, so derive from data points).
            let c = overlay_px(painter, t, center.0, center.1);
            let edge = overlay_px(painter, t, center.0 + radius, center.1);
            let rpx = (edge.x - c.x).abs();
            if let Some(fc) = fill {
                painter.circle_filled(c, rpx, fc);
            }
            // Outline as a 64-gon so dash/dot styling applies (egui has no dashed
            // circle stroke); solid styles still look round at this segment count.
            let n = 64usize;
            let pts: Vec<Pos2> = (0..n)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / n as f32;
                    egui::pos2(c.x + rpx * a.cos(), c.y + rpx * a.sin())
                })
                .collect();
            outline(pts);
        }
        Roi::Ellipse { .. } => {
            // silx's 27-point outline, mapped through the data→pixel transform
            // so non-uniform axis scaling is honored.
            let pts: Vec<Pos2> = roi
                .ellipse_outline()
                .unwrap_or_default()
                .into_iter()
                .map(|(x, y)| overlay_px(painter, t, x, y))
                .collect();
            if let Some(fc) = fill {
                painter.add(egui::Shape::convex_polygon(pts.clone(), fc, Stroke::NONE));
            }
            outline(pts);
        }
        Roi::Arc(ArcGeometry::Circle {
            center,
            radius,
            weight,
            start_angle,
            end_angle,
        }) => {
            // Annular-sector outline in data space, then mapped to pixels (the
            // transform may scale axes differently, so sample in data space —
            // silx samples the arc with up to ~100 angular steps). The sector is
            // non-convex, so it is drawn as the closed outline only (silx draws
            // the arc shape with `setFill(False)`). The reported inner radius is
            // clamped at 0 (arc_inner_radius); the stored weight is untouched.
            let inner = arc_inner_radius(*radius, *weight);
            let outer = arc_outer_radius(*radius, *weight);
            let pts: Vec<Pos2> = arc_outline(*center, inner, outer, *start_angle, *end_angle)
                .into_iter()
                .map(|(x, y)| overlay_px(painter, t, x, y))
                .collect();
            outline(pts);
        }
        Roi::Arc(band @ ArcGeometry::Rect { .. }) => {
            let pts: Vec<Pos2> = band
                .rect_corners()
                .into_iter()
                .flatten()
                .map(|(x, y)| overlay_px(painter, t, x, y))
                .collect();
            outline(pts);
        }
        Roi::Band {
            begin,
            end,
            width: bw,
        } => {
            if mode == Some(RoiInteractionMode::BandUnbounded) {
                // silx UnboundedMode: draw the three parallel lines spanned across
                // the view instead of the bounded corner polygon, and no fill (the
                // unbounded region is infinite).
                if let Some(segs) =
                    roi.band_unbounded_segments((t.x.min, t.x.max), (t.y.min, t.y.max))
                {
                    for seg in segs {
                        let line: Vec<Pos2> = seg
                            .iter()
                            .map(|&(x, y)| overlay_px(painter, t, x, y))
                            .collect();
                        draw_styled_line(painter, line, color, width, &line_style, gap_color);
                    }
                }
            } else {
                // BoundedMode (default): the four band corners form a convex
                // quadrilateral (rotated rect).
                let corners = band_corners_data(*begin, *end, *bw);
                let pts: Vec<Pos2> = corners
                    .iter()
                    .map(|&(x, y)| overlay_px(painter, t, x, y))
                    .collect();
                if let Some(fc) = fill {
                    painter.add(egui::Shape::convex_polygon(pts.clone(), fc, Stroke::NONE));
                }
                outline(pts);
            }
        }
        // silx `HorizontalRangeROI` (items/roi.py:1389-1409): two line
        // markers, and a dotted centre one while editable (`_updateEditable`,
        // :1448-1464); no fill, and neither the highlight nor a gap colour
        // restyles them (`_updatedStyle`, :1434-1438). `HRange`, which silx
        // lacks, is its transpose.
        Roi::VRange { x: (a, b) } | Roi::HRange { y: (a, b) } => {
            let area = t.area;
            let clipped = painter.with_clip_rect(area.intersect(painter.clip_rect()));
            let centre = appearance
                .editable
                .then_some(((a + b) * 0.5, &LineStyle::Dotted));
            let ends = [(*a, &line_style), (*b, &line_style)];
            for (v, style) in centre.into_iter().chain(ends) {
                let path = if matches!(roi, Roi::VRange { .. }) {
                    vline_path(origin, area, overlay_px(painter, t, v, t.y.min).x)
                } else {
                    hline_path(origin, area, overlay_px(painter, t, t.x.min, v).y)
                };
                draw_styled_line(&clipped, path, color, width, style, None);
            }
        }
        Roi::Rect { .. } => {
            let r = roi.screen_rect(t);
            if let Some(fc) = fill {
                painter.rect_filled(r, egui::CornerRadius::ZERO, fc);
            }
            outline(vec![
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]);
        }
    }

    // Handle glyphs (silx `HandleBasedROI` markers): one per `roi.handles()`.
    // A PointROI's own symbol doubles as its handle (silx `PointROI` is a single
    // marker, not a `HandleBasedROI`), so it is not drawn over again.
    if !matches!(roi, Roi::Point { .. }) {
        let symbols = handle_symbols(roi, mode, handles.closed_ends);
        draw_handle_glyphs(painter, t, handles.shown, color, &symbols);
    }

    // silx draws the name as the plain-text label of a marker in the ROI colour
    // (no background), at the ROI's label handle or its line marker.
    if let (Some(name), Some((attach, anchor))) = (
        appearance.name.filter(|s| !s.is_empty()),
        roi_label_placement(painter, roi, appearance.editable, t),
    ) {
        draw_marker_label(
            painter,
            &MarkerLabel {
                attach,
                anchor,
                text: name,
                color: appearance.label_color.unwrap_or(color),
                bg: appearance.label_background,
                font: None,
            },
            (3.0, 3.0),
        );
    }
}

/// Draw only the name label of `roi` in `color`, where silx hangs it (the plain
/// marker text of a profile ROI's line marker, `rois.py` `setName("Profile")`).
pub fn draw_roi_name(painter: &Painter, t: &Transform, roi: &Roi, name: &str, color: Color32) {
    if name.is_empty() {
        return;
    }
    if let Some((attach, anchor)) = roi_label_placement(painter, roi, false, t) {
        draw_marker_label(
            painter,
            &MarkerLabel {
                attach,
                anchor,
                text: name,
                color,
                bg: None,
                font: None,
            },
            (3.0, 3.0),
        );
    }
}

/// Where silx puts a ROI's name and how the text hangs from that point
/// (`BackendOpenGL._renderItems` marker text): a label handle or point marker
/// hangs below-right of its point (above-right when the Y axis is inverted); a
/// horizontal line's marker sits above its right end; a vertical line's, and a
/// vertical range's (`HorizontalRangeROI._updateText`: the min marker, or the
/// centre marker while editable), at the right of its top end.
fn roi_label_placement(
    painter: &Painter,
    roi: &Roi,
    editable: bool,
    t: &Transform,
) -> Option<(Pos2, TextAnchor)> {
    let area = t.area;
    let px = |x: f64| overlay_px(painter, t, x, t.y.min).x;
    let py = |y: f64| overlay_px(painter, t, t.x.min, y).y;
    if let Some((x, y)) = roi.label_position() {
        let anchor = if t.y.inverted {
            TextAnchor::BottomLeft
        } else {
            TextAnchor::TopLeft
        };
        return Some((pos2(px(x), py(y)), anchor));
    }
    match roi {
        Roi::HLine { y } => Some((pos2(area.right(), py(*y)), TextAnchor::BottomRight)),
        Roi::VLine { x } => Some((pos2(px(*x), area.top()), TextAnchor::TopLeft)),
        Roi::VRange { x } => {
            let x = if editable {
                (x.0 + x.1) * 0.5
            } else {
                x.0.min(x.1)
            };
            Some((pos2(px(x), area.top()), TextAnchor::TopLeft))
        }
        Roi::HRange { y } => {
            let y = if editable {
                (y.0 + y.1) * 0.5
            } else {
                y.0.min(y.1)
            };
            Some((pos2(area.right(), py(y)), TextAnchor::BottomRight))
        }
        _ => None,
    }
}

/// Draw a polyline `path` honoring a [`LineStyle`]: solid for `Solid`, dashes
/// for the dashed styles, nothing for `None`. The gaps of a dashed line take
/// `gap_color` when it is set (silx `gapcolor`).
///
/// The pixels are those of the curve shader: silx draws overlay lines with the
/// same program (`GLLines2D`, GLPlotCurve.py:457, 490), each segment of the
/// strip on its own.
pub(crate) fn draw_styled_line(
    painter: &Painter,
    path: Vec<Pos2>,
    color: Color32,
    width: f32,
    line_style: &LineStyle,
    gap_color: Option<Color32>,
) {
    if path.len() < 2 || !line_style.draws_line() {
        return;
    }
    let ppp = painter.ctx().pixels_per_point();
    let path = gl_line_raster(&path, ppp);
    // `width` is in points: silx `glLineWidth(width / 72 * dpi)`
    // (GLPlotCurve.py:490), where `dpi` includes the device pixel ratio.
    let width = points_to_px(width, dots_per_inch(painter.ctx()));
    let half = 0.5 * gl_smooth_line_width(width * ppp);
    let clip = painter.clip_rect() * ppp;
    // The dash pattern and distance are in logical px and keep the unrounded
    // width (GLPlotCurve.py:422). The distance runs on from one segment to the
    // next (`distancesFromArrays`, GLPlotCurve.py:136).
    let dash = line_style.dash_lengths(width);
    let mut distance = dash.map_or(0.0, |(offset, _)| offset);
    let mut mesh = egui::Mesh::default();
    for edge in path.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        // The fragment shader picks dash or gap by the distance at the pixel
        // centre (GLPlotCurve.py:337-345); `along` is in device px.
        let color_at = |along: f32| {
            let Some((_, [on, off, on2, off2])) = dash else {
                return Some(color);
            };
            let phase = (distance + along / ppp).rem_euclid(on + off + on2 + off2);
            if dash_on(phase, [on, off, on2, off2]) {
                Some(color)
            } else {
                gap_color
            }
        };
        let ends = [(a.to_vec2() * ppp), (b.to_vec2() * ppp)];
        add_gl_segment(&mut mesh, ends, half, clip, ppp, color_at);
        distance += (b - a).length();
    }
    if !mesh.is_empty() {
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Whether `phase`, a distance within one dash period, is on a dash. silx's gap
/// test is strict (GLPlotCurve.py:342): a dash includes both its ends.
fn dash_on(phase: f32, [on, off, on2, _]: [f32; 4]) -> bool {
    phase <= on || (phase >= on + off && phase <= on + off + on2)
}

/// The width a silx GL_LINE_SMOOTH line of `width_px` is drawn at, as
/// `render::gpu_curve` rounds it: to 0.125 px, at least 0.5.
fn gl_smooth_line_width(width_px: f32) -> f32 {
    ((width_px * 8.0).round() / 8.0).max(0.5)
}

// `gl_cross_coverage`, `gl_thin_line_end_covers` and `gl_line_coverage` are
// those of `render/shaders/gl_line.wgsl`: silx only requests the smoothing
// (GLPlotCurve.py:457, 490), and the rules are raw-GL measurements on the
// reference driver (NVIDIA 620.70.06).

/// Coverage across the line, `dist` px off its centre: the covered area in 16
/// steps, under 1/16 left blank.
fn gl_cross_coverage(half: f32, dist: f32) -> f32 {
    let area = (half + 0.5 - dist.abs()).clamp(0.0, 1.0);
    let step16 = (area * 16.0).floor().min(15.0);
    (step16 + if step16 >= 8.0 { 0.5 } else { 0.0 }) / 15.5
}

/// Up to this width a smooth line keeps the ends of an aliased one.
const GL_THIN_LINE_PX: f32 = 2.0;

/// A wider line reaches this far past each endpoint, covered by area in 16ths.
const GL_WIDE_LINE_END_PX: f32 = 0.125;

/// Whether a thin line from `a` to `b` draws the pixel centred on `p`: it takes
/// whole columns (rows if y-major), those whose pixel diamond the centre line
/// leaves after `a` and no later than `b`. y points up, as in GL.
fn gl_thin_line_end_covers(a: Vec2, b: Vec2, p: Vec2) -> bool {
    let x_major = (b.x - a.x).abs() >= (b.y - a.y).abs();
    let major_first = |v: Vec2| if x_major { v } else { vec2(v.y, v.x) };
    let (a, b, p) = (major_first(a), major_first(b), major_first(p));
    let along = (b.x - a.x).signum();
    // Minor-axis step per pixel travelled, in [-1, 1].
    let m = (b.y - a.y) / (b.x - a.x).abs();
    // The centre line's offset in this column from the centre of its pixel.
    let d = (a.y + m * along * (p.x - a.x) - p.y + 0.5).rem_euclid(1.0) - 0.5;
    let u = if d >= -0.5 * m {
        (0.5 - d) / (1.0 + m)
    } else {
        (0.5 + d) / (1.0 - m)
    };
    let leaves = along * p.x + u;
    along * a.x < leaves && leaves <= along * b.x
}

/// Coverage of the pixel centred on `p` by the line from `a` to `b`, in device
/// px with y down.
fn gl_line_coverage(half: f32, a: Vec2, b: Vec2, p: Vec2) -> f32 {
    let length = (b - a).length();
    let dir = (b - a) / length;
    let across = gl_cross_coverage(half, dir.x * (p.y - a.y) - dir.y * (p.x - a.x));
    if 2.0 * half <= GL_THIN_LINE_PX {
        let up = |v: Vec2| vec2(v.x, -v.y);
        let covers = gl_thin_line_end_covers(up(a), up(b), up(p));
        return if covers { across } else { 0.0 };
    }
    let s = (p - a).dot(dir);
    let inside = (s + 0.5).min(length + GL_WIDE_LINE_END_PX) - (s - 0.5).max(-GL_WIDE_LINE_END_PX);
    let step16 = (inside.clamp(0.0, 1.0) * 16.0).round_ties_even();
    across * if step16 >= 16.0 { 1.0 } else { step16 / 15.5 }
}

/// Add to `mesh` one quad for each pixel within `clip` that the segment `ends`
/// covers, all in device px. `color_at` takes the pixel's distance along the
/// segment and returns `None` for a pixel it leaves blank.
fn add_gl_segment(
    mesh: &mut egui::Mesh,
    [a, b]: [Vec2; 2],
    half: f32,
    clip: Rect,
    ppp: f32,
    color_at: impl Fn(f32) -> Option<Color32>,
) {
    let delta = b - a;
    let length = delta.length();
    if !length.is_finite() || length <= 1e-6 {
        return;
    }
    // Walk the major axis: `swap` maps (major, minor) to (x, y) and back.
    let x_major = delta.x.abs() >= delta.y.abs();
    let swap = |v: Vec2| if x_major { v } else { vec2(v.y, v.x) };
    let (a2, d2) = (swap(a), swap(delta));
    let (lo, hi) = (swap(clip.min.to_vec2()), swap(clip.max.to_vec2()));
    let reach = half + 1.0;
    let across = reach * length / d2.x.abs();
    let first = (a2.x.min(a2.x + d2.x) - reach).max(lo.x).floor() as i64;
    let last = (a2.x.max(a2.x + d2.x) + reach).min(hi.x).ceil() as i64;
    for major in first..last {
        let major = major as f32 + 0.5;
        let centre = a2.y + d2.y / d2.x * (major - a2.x);
        let from = (centre - across).max(lo.y).floor() as i64;
        let to = (centre + across).min(hi.y).ceil() as i64;
        for minor in from..to {
            let p = swap(vec2(major, minor as f32 + 0.5));
            let coverage = gl_line_coverage(half, a, b, p);
            if coverage <= 0.0 {
                continue;
            }
            if let Some(color) = color_at((p - a).dot(delta) / length) {
                let corner = ((p - Vec2::splat(0.5)) / ppp).to_pos2();
                mesh.add_colored_rect(
                    Rect::from_min_size(corner, Vec2::splat(1.0 / ppp)),
                    color.gamma_multiply(coverage),
                );
            }
        }
    }
}

/// silx's `local_smoothstep` (GLSL 1.20 has no reversed-edge `smoothstep`).
fn gl_smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// silx `alphaSymbol` (GLPlotCurve.py:612-745) for the point sprite of half
/// extent `half` device px, at the pixel centred `d` device px from its centre,
/// y down. The same rule as `markers.wgsl`, which draws curve symbols.
fn gl_symbol_coverage(symbol: Symbol, half: f32, d: Vec2) -> f32 {
    let uv = d / half;
    let (x, y) = (d.x, d.y);
    let hard = |inside: bool| f32::from(u8::from(inside));
    let stroke = |distance: f32| gl_smoothstep(1.5, 0.5, distance);
    let tick = |blank: bool, distance: f32| if blank { 0.0 } else { stroke(distance) };
    let caret = |side: bool, wedge: f32| {
        if side && wedge >= -0.1 {
            gl_smoothstep(-0.1, 0.1, wedge)
        } else {
            0.0
        }
    };
    match symbol {
        Symbol::Circle | Symbol::Point => (half * (1.0 - uv.length())).clamp(0.0, 1.0),
        Symbol::Square | Symbol::Pixel => 1.0,
        Symbol::Diamond => (half * (1.0 - uv.x.abs() - uv.y.abs())).clamp(0.0, 1.0),
        Symbol::Cross => {
            let size = 2.0 * half;
            let cell = |v: f32| (size * (v * 0.5 + 0.5)).floor() + 0.5;
            let (cx, cy) = (cell(uv.x), cell(uv.y));
            stroke((cx - cy).abs().min((cx + cy - size).abs()))
        }
        Symbol::Plus => stroke(x.abs().min(y.abs())),
        Symbol::Triangle => {
            let edge = |a: Vec2, b: Vec2| (b - a).x * (uv - a).y - (b - a).y * (uv - a).x;
            let [a, b, c] = [vec2(0.0, -1.0), vec2(-0.866, 0.5), vec2(0.866, 0.5)];
            let sides = [edge(a, b), edge(b, c), edge(c, a)];
            hard(sides.iter().all(|&e| e >= 0.0) || sides.iter().all(|&e| e <= 0.0))
        }
        Symbol::VerticalLine => stroke(x.abs()),
        Symbol::HorizontalLine => stroke(y.abs()),
        Symbol::TickLeft => tick(x > 0.5, y.abs()),
        Symbol::TickRight => tick(x < -0.5, y.abs()),
        Symbol::TickUp => tick(y > 0.5, x.abs()),
        Symbol::TickDown => tick(y < -0.5, x.abs()),
        Symbol::CaretLeft => caret(x > 0.5, x.abs() - y.abs()),
        Symbol::CaretRight => caret(x < 0.5, x.abs() - y.abs()),
        Symbol::CaretUp => caret(y > 0.5, y.abs() - x.abs()),
        Symbol::CaretDown => caret(y < 0.5, y.abs() - x.abs()),
        Symbol::Heart => {
            let p = uv * 0.75 + vec2(0.0, 0.25);
            let h = (p.x.atan2(-p.y) / std::f32::consts::PI).abs();
            let rim = (13.0 * h - 22.0 * h * h + 10.0 * h * h * h) / (6.0 - 5.0 * h);
            gl_smoothstep(0.1, 0.001, (p.length() - rim).clamp(0.0, 1.0))
        }
    }
}

/// Draw the point sprite silx's `Points2D` rasterises for `symbol` at `c`, with
/// `size` in points: one quad for each device pixel it covers.
fn draw_gl_marker_symbol(painter: &Painter, c: Pos2, symbol: Symbol, size: f32, color: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    let half = 0.5 * symbol.render_size_px(size, dots_per_inch(painter.ctx()), ppp);
    let c = c.to_vec2() * ppp;
    // The sprite's pixels are those of the curve marker quad, which sits the
    // GL tie shift down (device px); the glyph is sampled unshifted.
    let shift = GL_TIE_SHIFT as f32;
    let clip = painter.clip_rect();
    let span = |at: f32, lo: f32, hi: f32| {
        let first = (at - half - 0.5).ceil().max((lo * ppp).floor());
        let end = (at + half - 0.5).ceil().min((hi * ppp).ceil());
        first as i64..end as i64
    };
    let mut mesh = egui::Mesh::default();
    for row in span(c.y + shift, clip.top(), clip.bottom()) {
        for col in span(c.x, clip.left(), clip.right()) {
            let p = vec2(col as f32 + 0.5, row as f32 + 0.5);
            let coverage = gl_symbol_coverage(symbol, half, p - c);
            if coverage > 0.0 {
                mesh.add_colored_rect(
                    Rect::from_min_size(
                        (p - Vec2::splat(0.5)).to_pos2() / ppp,
                        Vec2::splat(1.0 / ppp),
                    ),
                    color.gamma_multiply(coverage),
                );
            }
        }
    }
    painter.add(mesh);
}

/// Draw one marker symbol as silx's matplotlib backend look: egui shapes of full
/// extent `size` (points) centred at `c`. Filled glyphs use `color`; the
/// stroked glyphs (+ × lines ticks carets) use a line weight scaled from the
/// size. Covers the full silx `_SUPPORTED_SYMBOLS` catalog ([`Symbol`]).
fn draw_matplotlib_marker_symbol(
    painter: &Painter,
    c: Pos2,
    symbol: Symbol,
    size: f32,
    color: Color32,
) {
    // `size` is in points; `render_size_px` applies silx's per-symbol overrides
    // and the points-to-pixels conversion.
    let ppp = painter.ctx().pixels_per_point();
    let size = symbol.render_size_px(size, dots_per_inch(painter.ctx()), ppp) / ppp;
    let r = (size * 0.5).max(1.0);
    let stroke = Stroke::new((size * 0.18).max(1.0), color);
    // Apex-then-arms helper for the open carets (mirrors the legend painter).
    let caret = |apex: Pos2, arm_a: Pos2, arm_b: Pos2| {
        painter.line_segment([apex, arm_a], stroke);
        painter.line_segment([apex, arm_b], stroke);
    };
    match symbol {
        Symbol::Circle => {
            painter.add(egui::Shape::circle_filled(c, r, color));
        }
        Symbol::Point => {
            painter.add(egui::Shape::circle_filled(c, r, color));
        }
        Symbol::Pixel => {
            painter.add(egui::Shape::rect_filled(
                Rect::from_center_size(c, vec2(size, size)),
                egui::CornerRadius::ZERO,
                color,
            ));
        }
        Symbol::Square => {
            painter.add(egui::Shape::rect_filled(
                Rect::from_center_size(c, vec2(size, size)),
                egui::CornerRadius::ZERO,
                color,
            ));
        }
        Symbol::Diamond => {
            let pts = vec![
                pos2(c.x, c.y - r),
                pos2(c.x + r, c.y),
                pos2(c.x, c.y + r),
                pos2(c.x - r, c.y),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Symbol::Triangle => {
            let pts = vec![
                pos2(c.x, c.y - r),
                pos2(c.x + r, c.y + r),
                pos2(c.x - r, c.y + r),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Symbol::Plus => {
            painter.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], stroke);
            painter.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], stroke);
        }
        Symbol::Cross => {
            painter.line_segment([pos2(c.x - r, c.y - r), pos2(c.x + r, c.y + r)], stroke);
            painter.line_segment([pos2(c.x - r, c.y + r), pos2(c.x + r, c.y - r)], stroke);
        }
        Symbol::VerticalLine => {
            painter.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], stroke);
        }
        Symbol::HorizontalLine => {
            painter.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], stroke);
        }
        Symbol::TickLeft => {
            painter.line_segment([pos2(c.x - r, c.y), c], stroke);
        }
        Symbol::TickRight => {
            painter.line_segment([c, pos2(c.x + r, c.y)], stroke);
        }
        Symbol::TickUp => {
            painter.line_segment([pos2(c.x, c.y - r), c], stroke);
        }
        Symbol::TickDown => {
            painter.line_segment([c, pos2(c.x, c.y + r)], stroke);
        }
        Symbol::CaretLeft => caret(
            pos2(c.x - r, c.y),
            pos2(c.x + r, c.y - r),
            pos2(c.x + r, c.y + r),
        ),
        Symbol::CaretRight => caret(
            pos2(c.x + r, c.y),
            pos2(c.x - r, c.y - r),
            pos2(c.x - r, c.y + r),
        ),
        Symbol::CaretUp => caret(
            pos2(c.x, c.y - r),
            pos2(c.x - r, c.y + r),
            pos2(c.x + r, c.y + r),
        ),
        Symbol::CaretDown => caret(
            pos2(c.x, c.y + r),
            pos2(c.x - r, c.y - r),
            pos2(c.x + r, c.y - r),
        ),
        Symbol::Heart => {
            // Two upper humps + a lower point: the egui-painter heart standing in
            // for the GPU cardioid marker (silx '♥'), sized to the marker extent.
            let hump = r * 0.5;
            let hy = c.y - r * 0.35;
            painter.add(egui::Shape::circle_filled(
                pos2(c.x - r * 0.45, hy),
                hump,
                color,
            ));
            painter.add(egui::Shape::circle_filled(
                pos2(c.x + r * 0.45, hy),
                hump,
                color,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    pos2(c.x - r * 0.95, hy),
                    pos2(c.x + r * 0.95, hy),
                    pos2(c.x, c.y + r * 0.95),
                ],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// Draw marker label `text` attached to the marker point `attach`, honoring the
/// marker's [`TextAnchor`] and the backend's fixed `pixel_padding` (silx
/// `pixel_offset`), optionally over a filled `bg` box.
///
/// Placement goes through the pure, headlessly-tested core: the sign-adjusted
/// pixel padding ([`TextAnchor::pixel_offset`]) shifts the anchor point, then the
/// galley's rect is positioned so the named anchor ([`TextAnchor::rect_offset`])
/// lands on that shifted point. The painter call itself is GPU/UI and so is not
/// covered by those tests.
/// silx `BackendOpenGL._TEXT_MARKER_PADDING`: the marker-label quad's padding.
const MARKER_TEXT_PADDING: f32 = 4.0;

fn draw_marker_label(painter: &Painter, label: &MarkerLabel<'_>, pixel_padding: (f32, f32)) {
    let MarkerLabel {
        attach,
        anchor,
        text,
        color,
        bg,
        font: marker_font,
    } = *label;
    // silx's default `QFont` is 10 pt (BackendOpenGL.py:1196).
    let dpi = dots_per_inch(painter.ctx());
    let text_px =
        marker_font.map_or_else(|| plot_font::text_px(dpi), |f| points_to_px(f.size_pt, dpi));
    let mut font = plot_font::font_id(painter.ctx(), text_px);
    if marker_font.is_some_and(|f| f.monospace) {
        font.family = egui::FontFamily::Monospace;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.trim_matches('\n').to_owned(), font, color);
    job.sections[0].format.italics = marker_font.is_some_and(|f| f.italic);
    let galley = painter.layout_job(job);
    // silx's offsets are device px (BackendOpenGL.py:491). Its `Text2D` quad is
    // the rasterised plain-text image plus `int(4 * dpr)` device px of padding
    // on every side (GLText.py render, `_TEXT_MARKER_PADDING`), aligned to the
    // anchor as a whole.
    let ppp = painter.ctx().pixels_per_point();
    let Some(image) = TextImage::of(painter, &galley, Raster::Plain) else {
        return;
    };
    let pad_dev = (MARKER_TEXT_PADDING * ppp).trunc();
    let quad = vec2(image.width + 2.0 * pad_dev, image.height + 2.0 * pad_dev) / ppp;
    let (ox, oy) = anchor.pixel_offset((pixel_padding.0 / ppp, pixel_padding.1 / ppp));
    let (rx, ry) = anchor.rect_offset((quad.x, quad.y));
    let quad_rect = Rect::from_min_size(attach + vec2(ox + rx, oy + ry), quad);
    if let Some(bg) = bg {
        painter.rect_filled(quad_rect, egui::CornerRadius::same(2), bg);
    }
    image.paint(painter, quad_rect.min, pad_dev, galley, color);
}

/// Matplotlib's default dpi: the size of a point in `BackendMatplotlib`.
const MPL_DPI: f32 = 100.0;

/// Baseline of line `k` of a 10 pt text, in device pixels below a `va="top"`
/// anchor: matplotlib 3.11 `Text._get_layout` at 100 dpi. A first line with ink
/// ("Min") has its own ascent, 11; below empty lines it is 11.94 + 16.67 `k`.
fn mpl_baseline(k: usize) -> f32 {
    match k {
        0 => 11.0,
        k => 11.943 + 16.669 * k as f32,
    }
}

/// One line of `em` device pixels as matplotlib's Agg renderer draws it, from
/// the pen origin `pen` (device px, on the baseline): each outline is moved by
/// the origin's 26.6 value after hinting and its bitmap blitted on whole pixels
/// (`backend_agg.py` `_draw_text_glyphs_and_boxes`, `_backend_agg.h`
/// `draw_text_image`).
fn draw_agg_text(
    painter: &Painter,
    pen: Pos2,
    em: f32,
    galley: std::sync::Arc<egui::Galley>,
    color: Color32,
) {
    let ppp = painter.ctx().pixels_per_point();
    let Some(row) = galley.rows.first() else {
        return;
    };
    let Some(first) = row.glyphs.first() else {
        return;
    };
    let origin = pen / ppp - vec2(first.pos.x, row.pos.y + first.pos.y);
    // Room for ink above the baseline and left of the pen.
    let margin = vec2(em.ceil(), 2.0 * em.ceil());
    let corner = pen.floor() - margin;
    let Some(image) = plot_font::glyph_image(
        Raster::Plain,
        galley.text(),
        em,
        MPL_DPI,
        (f64::from(pen.x - corner.x), f64::from(pen.y - corner.y)),
    ) else {
        painter.galley(origin, galley, color);
        return;
    };
    let rect = Rect::from_min_size(
        corner + vec2(image.left as f32, 0.0),
        vec2(image.width as f32, image.height as f32),
    );
    let uv = [
        pos2(0.0, 0.0),
        pos2(1.0, 0.0),
        pos2(1.0, 1.0),
        pos2(0.0, 1.0),
    ];
    let rect = Rect::from_min_max(rect.min / ppp, rect.max / ppp);
    paint_coverage(painter, &image, galley.text(), rect, uv, color);
    #[cfg(test)]
    record_text(painter.ctx(), TextShape::new(origin, galley, color));
}

/// A vertical marker as silx's matplotlib backend draws it
/// (`BackendMatplotlib.addMarker`): `axvline` of `linewidth` 1 pt (1.39 px at
/// 100 dpi, antialiased, centred on its pixel), and `_TextWithOffset(x, 1.0,
/// text, ha="left", va="top")` with pixel offset (5, 3) from 1 % of the half
/// span below the top (`updateMarkerText`); matplotlib keeps every `\n` as a
/// line, unlike the OpenGL backend's `strip("\n")`.
fn draw_matplotlib_vline(painter: &Painter, area: Rect, px: f32, m: &Marker, color: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    let centre = (px * ppp + 1e-3).floor() + 0.5;
    let line_px = m.line_width * MPL_DPI / 72.0;
    let side = ((line_px - 1.0) / 2.0).clamp(0.0, 1.0);
    let colour = |alpha: f32| {
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        Color32::from_rgba_unmultiplied(r, g, b, (f32::from(a) * alpha).round() as u8)
    };
    let mut mesh = egui::Mesh::default();
    for (x, alpha) in [(-1.0, side), (0.0, 1.0), (1.0, side)] {
        let r = Rect::from_min_max(
            pos2((centre + x - 0.5) / ppp, area.top()),
            pos2((centre + x + 0.5) / ppp, area.bottom()),
        );
        mesh.add_colored_rect(r, colour(alpha));
    }
    painter.add(egui::Shape::mesh(mesh));
    let Some(text) = &m.text else { return };
    let em = 10.0 * MPL_DPI / 72.0;
    let top = (area.top() + 0.005 * area.height()) * ppp + 3.0;
    // Agg takes the label's unsnapped position, unlike the line.
    let x = px * ppp + 5.0;
    for (k, line) in text.split('\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let font = plot_font::font_id(painter.ctx(), em / ppp);
        let galley = painter.layout_no_wrap(line.to_owned(), font, color);
        draw_agg_text(painter, pos2(x, top + mpl_baseline(k)), em, galley, color);
    }
}

/// silx `GLPlotFrame.dataToPixel` truncates to an integer device pixel
/// (GLPlotFrame.py:758); markers are placed at that pixel, not at the exact
/// data position.
fn snap_device_px(v: f32, ppp: f32) -> f32 {
    (v * ppp).floor() / ppp
}

/// [`snap_device_px`] on both axes: the one rule for every overlay item
/// (markers, shapes, ROIs, lines). Curves, images and triangles go through the
/// GPU matrix in silx and stay unsnapped.
fn snap_pos(p: Pos2, ppp: f32) -> Pos2 {
    pos2(snap_device_px(p.x, ppp), snap_device_px(p.y, ppp))
}

/// silx draws every stroked overlay item (markers, shapes, ROIs, lines) with
/// `GLLines2D`: `GL_LINE_SMOOTH` (GLPlotCurve.py:457), so the coverage is
/// analytic, and each vertex sits on the boundary of its truncated device
/// pixel (`GLPlotFrame.dataToPixel`, GLPlotFrame.py:758). Takes and returns
/// logical pixels. The frame, grid and ticks are not smooth lines and keep
/// [`vline_span`] and [`hline_span`].
fn gl_line_raster(path: &[Pos2], ppp: f32) -> Vec<Pos2> {
    path.iter()
        .map(|p| {
            pos2(
                (p.x * ppp + 1e-3).floor() / ppp,
                (p.y * ppp + 1e-3).floor() / ppp,
            )
        })
        .collect()
}

fn snap_all(pts: Vec<Pos2>, painter: &Painter) -> Vec<Pos2> {
    let ppp = painter.ctx().pixels_per_point();
    pts.into_iter().map(|p| snap_pos(p, ppp)).collect()
}

fn overlay_px(painter: &Painter, t: &Transform, x: f64, y: f64) -> Pos2 {
    snap_pos(t.data_to_pixel(x, y), painter.ctx().pixels_per_point())
}

/// A full-width line at `y`. silx's GL path starts at the widget's left edge,
/// `origin.x` (`(0, width)`), so its dash phase does too.
fn hline_path(origin: Pos2, area: Rect, y: f32) -> Vec<Pos2> {
    vec![pos2(origin.x, y), pos2(area.right(), y)]
}

/// [`hline_path`] for a full-height line, from the widget's top edge.
fn vline_path(origin: Pos2, area: Rect, x: f32) -> Vec<Pos2> {
    vec![pos2(x, origin.y), pos2(x, area.bottom())]
}

/// Draw each marker over the data area (silx `addMarker`): point markers as a
/// symbol, vertical/horizontal markers as a full-span line in the marker's line
/// style, each with optional label text. A marker bound to the right (y2) axis
/// uses `t_right` when present (`doc/design.md` §8). An unset colour draws in
/// `data_foreground` ([`Plot::data_foreground`](crate::core::plot::Plot::data_foreground)).
pub fn draw_markers(
    painter: &Painter,
    t_left: &Transform,
    t_right: Option<&Transform>,
    markers: &[Marker],
    data_foreground: Color32,
) {
    let mut labels = Vec::new();
    let how = MarkerPaint {
        look: BackendLook::OpenGl,
        origin: t_left.area.min,
        data_foreground,
    };
    for m in markers {
        draw_marker(painter, how, t_left, t_right, m, &mut labels);
    }
    draw_marker_labels(painter, &labels);
}

/// A marker label held back until every overlay item is drawn (silx
/// `_renderItems` collects them and draws them after the loop).
struct MarkerLabel<'a> {
    attach: Pos2,
    anchor: TextAnchor,
    text: &'a str,
    color: Color32,
    bg: Option<Color32>,
    font: Option<MarkerFont>,
}

/// Each label with the plot area its marker was scissored to.
fn draw_marker_labels(painter: &Painter, labels: &[(Rect, MarkerLabel<'_>)]) {
    for (area, l) in labels {
        let clipped = painter.with_clip_rect(area.intersect(painter.clip_rect()));
        draw_marker_label(&clipped, l, (3.0, 3.0));
    }
}

/// How markers are drawn: the backend look, the widget corner full-span lines
/// start from, and the colour an unset marker takes.
#[derive(Clone, Copy)]
struct MarkerPaint {
    look: BackendLook,
    origin: Pos2,
    data_foreground: Color32,
}

/// Draw one marker's symbol or line now and push its label onto `labels`.
fn draw_marker<'a>(
    painter: &Painter,
    MarkerPaint {
        look,
        origin,
        data_foreground,
    }: MarkerPaint,
    t_left: &Transform,
    t_right: Option<&Transform>,
    m: &'a Marker,
    labels: &mut Vec<(Rect, MarkerLabel<'a>)>,
) {
    let ppp = painter.ctx().pixels_per_point();
    let color = m.color.resolve(data_foreground);
    {
        let t = match (m.y_axis, t_right) {
            (YAxis::Right, Some(tr)) => tr,
            _ => t_left,
        };
        let area = t.area;
        // silx scissors the overlay to the plot area.
        let clipped = painter.with_clip_rect(area.intersect(painter.clip_rect()));
        match m.kind {
            MarkerKind::Point { symbol, size, .. } => {
                let pos = m.screen_point(t).expect("point marker has a screen point");
                if !area.contains(pos) {
                    return;
                }
                let pos = snap_pos(pos, ppp);
                match (symbol, look) {
                    (Some(symbol), BackendLook::OpenGl) => {
                        draw_gl_marker_symbol(painter, pos, symbol, size, color);
                    }
                    (Some(symbol), BackendLook::Matplotlib) => {
                        draw_matplotlib_marker_symbol(painter, pos, symbol, size, color);
                    }
                    (None, _) => {}
                }
                if let Some(text) = &m.text {
                    // silx GL offsets the label a fixed 3 device px, symbol or not.
                    labels.push((
                        area,
                        MarkerLabel {
                            attach: pos,
                            anchor: m.text_anchor,
                            text,
                            color,
                            bg: m.bgcolor,
                            font: m.font,
                        },
                    ));
                }
            }
            MarkerKind::VLine { .. } => {
                let px = m.screen_x(t).expect("vline marker has a screen x");
                if !(area.left()..=area.right()).contains(&px) {
                    return;
                }
                if look == BackendLook::Matplotlib {
                    draw_matplotlib_vline(&clipped, area, px, m, color);
                    return;
                }
                draw_styled_line(
                    &clipped,
                    vline_path(origin, area, px),
                    color,
                    m.line_width,
                    &m.line_style,
                    None,
                );
                let px = snap_device_px(px, ppp);
                if let Some(text) = &m.text {
                    // silx XMarker: text at the top of the line, ha="left",
                    // va="top", pixel_offset (5, 3).
                    draw_marker_label(
                        &clipped,
                        &MarkerLabel {
                            attach: pos2(px, area.top()),
                            anchor: m.text_anchor,
                            text,
                            color,
                            bg: m.bgcolor,
                            font: m.font,
                        },
                        (3.0, 3.0),
                    );
                }
            }
            MarkerKind::HLine { .. } => {
                let py = m.screen_y(t).expect("hline marker has a screen y");
                if !(area.top()..=area.bottom()).contains(&py) {
                    return;
                }
                draw_styled_line(
                    &clipped,
                    hline_path(origin, area, py),
                    color,
                    m.line_width,
                    &m.line_style,
                    None,
                );
                let py = snap_device_px(py, ppp);
                if let Some(text) = &m.text {
                    // silx OpenGL YMarker: text at the right edge of the line,
                    // right-aligned above it, pixelOffset 3.
                    draw_marker_label(
                        &clipped,
                        &MarkerLabel {
                            attach: pos2(area.right(), py),
                            anchor: m.text_anchor,
                            text,
                            color,
                            bg: m.bgcolor,
                            font: m.font,
                        },
                        (3.0, 3.0),
                    );
                }
            }
        }
    }
}

/// The overlay layer (silx `_renderItems(overlay=True)`): every overlay shape,
/// line, marker and ROI.
pub struct OverlayItems<'a> {
    pub shapes: &'a [Shape],
    pub lines: &'a [Line],
    pub markers: &'a [Marker],
    pub rois: &'a [ManagedRoi],
    pub(crate) look: BackendLook,
    /// The widget's top-left corner, where full-span lines start.
    pub(crate) frame: Rect,
    /// [`Plot::data_foreground`](crate::core::plot::Plot::data_foreground),
    /// which unset item colours draw in.
    pub(crate) data_foreground: Color32,
}

/// Draw `items` back to front by z, then insertion order ([`DrawSeq`]), marker labels
/// after all of them. Non-overlay shapes and lines belong to the base layer and
/// are skipped.
pub fn draw_overlay_items(
    painter: &Painter,
    t_left: &Transform,
    t_right: Option<&Transform>,
    items: &OverlayItems<'_>,
    roi_color: Color32,
    style: &Style,
) {
    enum Entry<'a> {
        Shape(&'a Shape),
        Line(&'a Line),
        Marker(&'a Marker),
        Roi(&'a ManagedRoi),
    }
    let mut entries: Vec<(DrawSeq, Entry<'_>)> = Vec::new();
    entries.extend(
        items
            .shapes
            .iter()
            .filter(|s| s.is_overlay)
            .map(|s| (s.seq, Entry::Shape(s))),
    );
    entries.extend(
        items
            .lines
            .iter()
            .filter(|l| l.is_overlay)
            .map(|l| (l.seq, Entry::Line(l))),
    );
    entries.extend(items.markers.iter().map(|m| (m.seq, Entry::Marker(m))));
    entries.extend(items.rois.iter().map(|r| (r.seq, Entry::Roi(r))));
    entries.sort_by(|a, b| a.0.cmp_stack(b.0));
    let mut labels = Vec::new();
    for (_, entry) in &entries {
        match entry {
            Entry::Shape(s) => draw_shapes_from(
                painter,
                items.frame,
                t_left,
                std::slice::from_ref(*s),
                true,
                items.data_foreground,
            ),
            Entry::Line(l) => draw_lines(
                painter,
                t_left,
                std::slice::from_ref(*l),
                true,
                items.data_foreground,
            ),
            Entry::Marker(m) => draw_marker(
                painter,
                MarkerPaint {
                    look: items.look,
                    origin: items.frame.min,
                    data_foreground: items.data_foreground,
                },
                t_left,
                t_right,
                m,
                &mut labels,
            ),
            Entry::Roi(r) => draw_rois_from(
                painter,
                items.frame.min,
                t_left,
                std::slice::from_ref(*r),
                roi_color,
                style,
            ),
        }
    }
    draw_marker_labels(painter, &labels);
}

/// Draw each per-vertex-colored triangle mesh in the data layer (silx
/// `addTriangles`), clipped to the data area. Each vertex is transformed
/// data→pixel via the shared transform, so the mesh follows pan/zoom and any
/// log / inverted / aspect axes (`doc/design.md` §8).
pub fn draw_triangles(painter: &Painter, t: &Transform, triangles: &[Triangles]) {
    let painter = painter.with_clip_rect(t.area);
    for tris in triangles {
        if tris.indices.is_empty() {
            continue;
        }
        painter.add(egui::Shape::mesh(tris.mesh(t)));
    }
}

/// Hatch the polygon `pts` (even-odd) as silx's OpenGL `FilledShape2D` does:
/// the whole device pixels whose centre is inside and where `gl_FragCoord.x -
/// gl_FragCoord.y` is a multiple of 20, y up from the bottom of the widget
/// `frame`.
pub(crate) fn hatch_polygon(painter: &Painter, frame: Rect, pts: &[Pos2], color: Color32) {
    const HATCH_STEP: i64 = 20;
    let ppp = painter.ctx().pixels_per_point();
    let origin = (frame.min.to_vec2() * ppp).round();
    let height = (frame.height() * ppp).round() as i64;
    // Device pixels from the widget's top-left.
    let px: Vec<Pos2> = pts
        .iter()
        .map(|p| pos2(p.x * ppp, p.y * ppp) - origin)
        .collect();
    let bounds = Rect::from_points(&px);
    let clip = painter.clip_rect();
    let clip = Rect::from_min_max(
        pos2(clip.min.x * ppp, clip.min.y * ppp) - origin,
        pos2(clip.max.x * ppp, clip.max.y * ppp) - origin,
    );
    let visible = bounds.intersect(clip);
    let mut mesh = egui::Mesh::default();
    for row in visible.top().floor() as i64..visible.bottom().ceil() as i64 {
        let y = row as f32 + 0.5;
        let mut xs: Vec<f32> = Vec::new();
        for (i, a) in px.iter().enumerate() {
            let b = px[(i + 1) % px.len()];
            if (a.y < y) != (b.y < y) {
                xs.push(a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y));
            }
        }
        xs.sort_by(f32::total_cmp);
        for &[x0, x1] in xs.as_chunks::<2>().0 {
            let first = (x0.max(visible.left()) - 0.5).ceil() as i64;
            let end = x1.min(visible.right());
            let mut col = first + (height - 1 - row - first).rem_euclid(HATCH_STEP);
            while (col as f32 + 0.5) < end {
                let min = pos2(col as f32, row as f32) + origin;
                mesh.add_colored_rect(
                    Rect::from_min_size(
                        pos2(min.x / ppp, min.y / ppp),
                        egui::Vec2::splat(1.0 / ppp),
                    ),
                    color,
                );
                col += HATCH_STEP;
            }
        }
    }
    if !mesh.is_empty() {
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Fill a (possibly concave) simple polygon with a solid `color` by drawing its
/// ear-clipping triangulation as a [`egui::Mesh`].
///
/// egui's [`egui::Shape::convex_polygon`] fills the convex interpretation of its
/// vertices, so a concave polygon's fill spills across the concavity; routing
/// through [`triangulate_simple_polygon`] makes the fill match the actual
/// outline (silx's matplotlib / pygfx backends fill concave polygons correctly).
/// Convex polygons triangulate to a fan, so this is correct for them too.
fn fill_polygon(painter: &Painter, pts: &[Pos2], color: Color32) {
    let tris = triangulate_simple_polygon(pts);
    if tris.is_empty() {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for &p in pts {
        mesh.colored_vertex(p, color);
    }
    for [a, b, c] in tris {
        mesh.add_triangle(a, b, c);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Draw the shapes whose [`Shape::is_overlay`] matches `overlay` over the data
/// area (silx `addShape`): filled and/or outlined polygons and rectangles, open
/// polylines, and full-span horizontal/vertical lines, in the shape's line
/// style. Drawing is clipped to the data area. Polygon/rectangle fill is drawn
/// as a triangulated [`egui::Mesh`] via `fill_polygon`, so concave polygons
/// fill correctly (`doc/design.md` §8).
///
/// The `overlay` filter is the silx `isOverlay` split (items/shape.py:54-73):
/// non-overlay shapes (`overlay = false`) belong to the base data layer and are
/// drawn under the overlay items (ROIs, markers, crosshair); overlay shapes
/// (`overlay = true`) belong to the overlay layer drawn on top of the chrome
/// (silx `_drawOverlays` / `set_animated`). The caller drives the two passes.
/// An unset colour draws in `data_foreground`.
pub fn draw_shapes(
    painter: &Painter,
    t: &Transform,
    shapes: &[Shape],
    overlay: bool,
    data_foreground: Color32,
) {
    draw_shapes_from(painter, t.area, t, shapes, overlay, data_foreground);
}

/// [`draw_shapes`] in the widget `frame`.
pub(crate) fn draw_shapes_from(
    painter: &Painter,
    frame: Rect,
    t: &Transform,
    shapes: &[Shape],
    overlay: bool,
    data_foreground: Color32,
) {
    let painter = painter.with_clip_rect(t.area);
    let area = t.area;
    for s in shapes.iter().filter(|s| s.is_overlay == overlay) {
        let color = s.color.resolve(data_foreground);
        match s.kind {
            ShapeKind::Polygon | ShapeKind::Rectangle => {
                let pts = snap_all(s.screen_points(t), &painter);
                if pts.len() < 2 {
                    continue;
                }
                if s.fill {
                    hatch_polygon(&painter, frame, &pts, color);
                }
                // Close the outline back to the first vertex.
                let mut path = pts;
                path.push(path[0]);
                draw_styled_line(
                    &painter,
                    path,
                    color,
                    s.line_width,
                    &s.line_style,
                    s.gap_color,
                );
            }
            ShapeKind::Polyline => {
                draw_styled_line(
                    &painter,
                    snap_all(s.screen_points(t), &painter),
                    color,
                    s.line_width,
                    &s.line_style,
                    s.gap_color,
                );
            }
            ShapeKind::HLine => {
                for &yv in &s.y {
                    let py = overlay_px(&painter, t, t.x.min, yv).y;
                    if !(area.top()..=area.bottom()).contains(&py) {
                        continue;
                    }
                    draw_styled_line(
                        &painter,
                        hline_path(frame.min, area, py),
                        color,
                        s.line_width,
                        &s.line_style,
                        s.gap_color,
                    );
                }
            }
            ShapeKind::VLine => {
                for &xv in &s.x {
                    let px = overlay_px(&painter, t, xv, t.y.min).x;
                    if !(area.left()..=area.right()).contains(&px) {
                        continue;
                    }
                    draw_styled_line(
                        &painter,
                        vline_path(frame.min, area, px),
                        color,
                        s.line_width,
                        &s.line_style,
                        s.gap_color,
                    );
                }
            }
        }
    }
}

/// Draw the infinite line items whose [`Line::is_overlay`] matches `overlay`
/// over the data area (silx `Line`, `items/shape.py:289-393`). Per line,
/// [`Line::clipped_segment`] computes the visible segment in data coordinates
/// against the current viewport (the data `(x_min, x_max)` × `(y_min, y_max)`
/// window from `t`); the two endpoints are then mapped data→pixel via the shared
/// transform and drawn with the line's style. A line that does not cross the
/// viewport produces no segment and is skipped (silx `__updatePoints` sets
/// `coordinates = None`). Drawing is clipped to the data area.
///
/// `Line` is a silx `_OverlayItem` (items/shape.py:289), so the `overlay` filter
/// is the same base-vs-overlay-layer split as [`draw_shapes`]. An unset colour
/// draws in `data_foreground`.
pub fn draw_lines(
    painter: &Painter,
    t: &Transform,
    lines: &[Line],
    overlay: bool,
    data_foreground: Color32,
) {
    let painter = painter.with_clip_rect(t.area);
    // The data-space viewport window the line is clipped against (silx uses the
    // axes' current limits). `Rect::min` is (x_min, y_min), `max` is (x_max,
    // y_max); the transform's per-axis min/max already fold in any aspect
    // expansion. silx Line is a numeric overlay (no log modeling), so the raw
    // window is used.
    let bounds = Rect::from_min_max(
        pos2(t.x.min as f32, t.y.min as f32),
        pos2(t.x.max as f32, t.y.max as f32),
    );
    for line in lines.iter().filter(|l| l.is_overlay == overlay) {
        if let Some((a, b)) = line.clipped_segment(bounds) {
            // `a`/`b` are data coordinates; map to pixels.
            let pa = overlay_px(&painter, t, a.x as f64, a.y as f64);
            let pb = overlay_px(&painter, t, b.x as f64, b.y as f64);
            draw_styled_line(
                &painter,
                vec![pa, pb],
                line.color.resolve(data_foreground),
                line.line_width,
                &line.line_style,
                line.gap_color,
            );
        }
    }
}

/// Format the cursor's wall-clock time for the crosshair readout: the epoch
/// `epoch` decomposed in `tz` as `YYYY-MM-DD HH:MM:SS.mmm`. Used when the X axis
/// is in [`TickMode::TimeSeries`] so the readout reads the same absolute time the
/// X tick labels do (silx `setTimeZone`), not the raw relative axis coordinate.
fn format_crosshair_time(epoch: f64, tz: TimeZone) -> String {
    let dt = DateTime::from_epoch_seconds_tz(epoch, tz);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        dt.year,
        dt.month,
        dt.day,
        dt.hour,
        dt.minute,
        dt.second,
        dt.microsecond / 1000
    )
}

/// The crosshair readout label `"<x>, <y>"` for cursor data coordinates `(x, y)`.
///
/// The X half honors the X-axis [`TickMode`]: [`TickMode::Numeric`] formats with
/// span-scaled decimals ([`format_coord`]); [`TickMode::TimeSeries`] formats the
/// wall-clock time of `x + x_time_offset` in `x_time_zone`, so the readout stays
/// consistent with the X tick labels (which are laid out over the same offset
/// epoch window). Y is always numeric.
fn crosshair_label(
    x: f64,
    y: f64,
    x_range: (f64, f64),
    y_range: (f64, f64),
    x_tick_mode: TickMode,
    x_time_offset: f64,
    x_time_zone: TimeZone,
) -> String {
    let x_str = match x_tick_mode {
        TickMode::TimeSeries => format_crosshair_time(x + x_time_offset, x_time_zone),
        TickMode::Numeric => format_coord(x, x_range.0, x_range.1),
    };
    format!("{}, {}", x_str, format_coord(y, y_range.0, y_range.1))
}

/// How the crosshair readout formats the X coordinate: per `x_tick_mode`
/// (numeric, or wall-clock time of `x + x_time_offset` in `x_time_zone` under
/// [`TickMode::TimeSeries`]) so it agrees with the X tick labels.
#[derive(Clone, Copy)]
pub struct CrosshairReadout {
    pub x_tick_mode: TickMode,
    pub x_time_offset: f64,
    pub x_time_zone: TimeZone,
}

/// Draw a crosshair through `pos` (clipped to the data area) and, when
/// `readout` is `Some`, a box with the data coordinates under the pointer
/// (`doc/design.md` §13 C1; silx draws no such box). `pos` is expected to lie
/// within `t.area`. An unset cursor colour draws in `data_foreground`.
pub fn draw_crosshair(
    painter: &Painter,
    t: &Transform,
    pos: Pos2,
    style: &Style,
    readout: Option<CrosshairReadout>,
    cursor: &GraphCursor,
    data_foreground: Color32,
) {
    let area = t.area;
    // silx draws with a raw `glLineWidth(linewidth)` (device pixels) through
    // `mouse_device_pixel + 0.5`, where the Qt mouse position is an integer
    // logical pixel (BackendOpenGL.py:298-303, 798-818).
    let ppp = painter.ctx().pixels_per_point();
    let (x, xw) = span_stroke(vline_span(pos.x * ppp + 0.5, cursor.linewidth), ppp);
    let (y, yw) = span_stroke(hline_span(pos.y * ppp + 0.5, cursor.linewidth), ppp);
    let width = cursor.linewidth / ppp;
    if cursor.linestyle.draws_line() {
        let lines = [
            ([pos2(area.left(), y), pos2(area.right(), y)], yw),
            ([pos2(x, area.top()), pos2(x, area.bottom())], xw),
        ];
        for (path, w) in lines {
            let stroke = Stroke::new(w, cursor.color.resolve(data_foreground));
            match cursor.linestyle.painter_dashes(width) {
                None => {
                    painter.line_segment(path, stroke);
                }
                Some((dashes, gaps, offset)) => {
                    for shape in
                        egui::Shape::dashed_line_with_offset(&path, stroke, &dashes, &gaps, offset)
                    {
                        painter.add(shape);
                    }
                }
            }
        }
    }
    let Some(CrosshairReadout {
        x_tick_mode,
        x_time_offset,
        x_time_zone,
    }) = readout
    else {
        return;
    };

    let (x, y) = t.pixel_to_data(pos);
    let label = crosshair_label(
        x,
        y,
        (t.x.min, t.x.max),
        (t.y.min, t.y.max),
        x_tick_mode,
        x_time_offset,
        x_time_zone,
    );
    let font = FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(label, font, style.text);
    let pad = egui::vec2(4.0, 2.0);
    let size = galley.size() + pad * 2.0;
    // Prefer the lower-right of the cursor; flip to stay inside the data area.
    let mut min = pos + egui::vec2(10.0, 10.0);
    if min.x + size.x > area.right() {
        min.x = pos.x - 10.0 - size.x;
    }
    if min.y + size.y > area.bottom() {
        min.y = pos.y - 10.0 - size.y;
    }
    painter.rect_filled(
        Rect::from_min_size(min, size),
        egui::CornerRadius::same(2),
        style.readout_bg,
    );
    painter.galley(min + pad, galley, style.text);
}

/// Clamp a colorbar label's center coordinate along the bar's long axis so the
/// full glyph extent (`half` = half the laid-out label size on that axis) stays
/// within the bar span `[lo_edge, hi_edge]`. The tick *mark* still sits at the
/// true value position; only the text is nudged inward at the extremes — a value
/// landing on a bar edge would otherwise center its label on the edge and
/// overhang into a gutter that may itself be clipped (e.g. ScatterView's
/// colorbar reaching the content edge, or `draw_colorbar`'s bar bottom with no
/// x-axis label below it). A no-op for interior ticks; falls back to the bar
/// center when the bar is shorter than the label (`lo > hi`, which would make
/// `clamp` panic). Shared by both colorbar renderers (`draw_colorbar` here and
/// [`crate::widget::colorbar::ColorBarWidget`]).
pub(crate) fn clamp_label_center(center: f32, lo_edge: f32, hi_edge: f32, half: f32) -> f32 {
    let lo = lo_edge + half;
    let hi = hi_edge - half;
    if lo <= hi {
        center.clamp(lo, hi)
    } else {
        0.5 * (lo_edge + hi_edge)
    }
}

#[cfg(test)]
mod tests {
    /// The pixel quads of the line meshes in `out`: the device pixel and its
    /// colour.
    fn line_pixels(out: &egui::FullOutput) -> Vec<((i32, i32), Color32)> {
        let ppp = out.pixels_per_point;
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .flat_map(|mesh| mesh.vertices.as_chunks::<4>().0)
            .map(|quad| {
                let corner = quad[0].pos * ppp;
                let pixel = (corner.x.round() as i32, corner.y.round() as i32);
                (pixel, quad[0].color)
            })
            .collect()
    }

    /// The coverage summed down device column `x`, in pixels.
    fn column_sum(pixels: &[((i32, i32), Color32)], x: i32) -> f32 {
        pixels
            .iter()
            .filter(|((px, _), _)| *px == x)
            .map(|(_, c)| f32::from(c.a()) / 255.0)
            .sum()
    }

    #[test]
    fn a_dash_includes_both_its_ends() {
        let pattern = [4.0, 2.0, 1.0, 2.0];
        for on in [0.0, 4.0, 6.0, 6.5, 7.0] {
            assert!(super::dash_on(on, pattern), "dash at {on}");
        }
        for gap in [4.25, 5.75, 7.25, 8.75] {
            assert!(!super::dash_on(gap, pattern), "gap at {gap}");
        }
    }

    /// silx's `getDotsPerInch` includes the device pixel ratio, so a line's GL
    /// width doubles at 2x and its width in logical pixels does not change.
    #[test]
    fn a_line_keeps_its_logical_width_at_2x() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .expect("root viewport")
            .native_pixels_per_point = Some(2.0);
        let out = ctx.run_headless(raw, |ui| {
            assert_eq!(ui.ctx().pixels_per_point(), 2.0);
            draw_styled_line(
                ui.painter(),
                vec![pos2(0.0, 10.0), pos2(100.0, 10.0)],
                Color32::WHITE,
                1.0,
                &LineStyle::Solid,
                None,
            );
        });
        // 2.667 device px, drawn as 2.625.
        let sum = column_sum(&line_pixels(&out), 50);
        assert!((sum - 2.625).abs() < 0.15, "{sum}");
    }

    /// silx draws overlay lines with `GL_LINE_SMOOTH` (GLPlotCurve.py:457): the
    /// vertex sits on the truncated device pixel's boundary.
    #[test]
    fn gl_line_raster_puts_vertices_on_device_pixel_boundaries() {
        let line = [pos2(10.4, 0.0), pos2(10.4, 50.0)];
        assert_eq!(
            gl_line_raster(&line, 1.0),
            vec![pos2(10.0, 0.0), pos2(10.0, 50.0)]
        );
        assert_eq!(
            gl_line_raster(&[pos2(10.6, 0.0)], 2.0),
            vec![pos2(10.5, 0.0)]
        );
        let flat = [pos2(0.0, 306.9), pos2(50.0, 306.9)];
        assert_eq!(gl_line_raster(&flat, 1.0)[0].y, 306.0);
    }

    /// `GL_LINE_STRIP` with `GL_LINE_SMOOTH` (GLPlotCurve.py:457, 490) rasterises
    /// every segment as its own antialiased line: no miter at a vertex, and
    /// the dashes of a corner are separate segments too.
    #[test]
    fn a_polyline_is_drawn_as_separate_segments_without_joins() {
        let ctx = egui::Context::default();
        let corner = vec![pos2(0.0, 0.0), pos2(40.0, 0.0), pos2(40.0, 40.0)];
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_styled_line(
                ui.painter(),
                corner.clone(),
                Color32::WHITE,
                1.0,
                &LineStyle::Solid,
                None,
            );
        });
        // Pixel (39, 0) is on both edges and blends twice.
        let shared = line_pixels(&out)
            .iter()
            .filter(|(pixel, _)| *pixel == (39, 0))
            .count();
        assert_eq!(shared, 2);
    }

    /// The dash shader tests each fragment's pixel centre and discards it, so
    /// a dash on an axis-aligned edge starts and ends on pixel boundaries
    /// (GLPlotCurve.py:337-345). A 1 pt "--" line at 101.6 dpi from x = 137:
    /// dash 5.22 px covers centres 137.5..141.5, the next dash begins at 7.48
    /// and takes the centre at 144.5.
    #[test]
    fn a_dashed_edge_is_cut_at_pixel_centres() {
        let ctx = egui::Context::default();
        crate::core::items::set_dots_per_inch(&ctx, 101.6);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_styled_line(
                ui.painter(),
                vec![pos2(137.0, 302.0), pos2(200.0, 302.0)],
                Color32::WHITE,
                1.0,
                &LineStyle::Dashed,
                None,
            );
        });
        let lit: Vec<i32> = line_pixels(&out)
            .iter()
            .filter(|((_, y), _)| *y == 302)
            .map(|((x, _), _)| *x)
            .take(16)
            .collect();
        let want: Vec<i32> = (137..142).chain(144..150).chain(152..157).collect();
        assert_eq!(lit, want);
    }

    /// The shader discards by distance along the line, so a diagonal dash ends
    /// hard, on the pixels whose centre lies in it
    /// (GLPlotCurve.py:337-345, :457).
    #[test]
    fn a_diagonal_dash_ends_square_without_feathering() {
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_styled_line(
                ui.painter(),
                vec![pos2(10.0, 10.0), pos2(70.0, 90.0)],
                Color32::WHITE,
                2.0,
                &LineStyle::Dashed,
                None,
            );
        });
        let width = crate::core::items::points_to_px(2.0, 96.0);
        let (offset, pattern) = LineStyle::Dashed.dash_lengths(width).unwrap();
        assert_eq!(offset, 0.0);
        let [on, off, ..] = pattern;
        let pixels = line_pixels(&out);
        assert!(!pixels.is_empty());
        for ((x, y), _) in pixels {
            let d = pos2(x as f32 + 0.5, y as f32 + 0.5) - pos2(10.0, 10.0);
            let along = d.dot(vec2(0.6, 0.8));
            assert!(along.rem_euclid(on + off) < on + 1e-3, "{along}");
        }
    }

    #[test]
    fn gl_line_raster_moves_a_diagonal_on_both_axes() {
        let line = [pos2(1.9, 2.9), pos2(8.2, 9.1)];
        let moved = gl_line_raster(&line, 1.0);
        assert_eq!(moved, vec![pos2(1.0, 2.0), pos2(8.0, 9.0)]);
    }

    /// The dash pattern is scaled by the unrounded line width (GLPlotCurve.py:422):
    /// a 1 pt "--" line at 101.6 dpi has 3.7 * 1.411 = 5.22 px dashes.
    #[test]
    fn a_dashed_line_scales_its_pattern_by_the_gl_width() {
        let ctx = egui::Context::default();
        crate::core::items::set_dots_per_inch(&ctx, 101.6);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_styled_line(
                ui.painter(),
                vec![pos2(0.0, 10.0), pos2(100.0, 10.0)],
                Color32::WHITE,
                1.0,
                &LineStyle::Dashed,
                None,
            );
        });
        let pixels = line_pixels(&out);
        // 3.7 * 1.411 = 5.22 px dashes take 5 pixel centres; 1.411 px is drawn
        // as 1.375, two 11/16 pixels on a boundary.
        let first_dash = (0..7).filter(|x| column_sum(&pixels, *x) > 0.0).count();
        assert_eq!(first_dash, 5);
        let sum = column_sum(&pixels, 2);
        assert!((sum - 1.482).abs() < 1e-2, "{sum}");
    }

    /// silx's full-width and full-height GL lines run from the widget's edge
    /// (BackendOpenGL.py `(0, width)` / `(0, height)`), so dashes start there,
    /// not at the plot area.
    #[test]
    fn full_span_lines_dash_from_the_widget_edge() {
        use crate::RoiLineStyle;
        use crate::core::shape::DrawSeq;
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let width = crate::core::items::points_to_px(1.0, 96.0);
        let [on, off, ..] = LineStyle::Dashed.dash_lengths(width).unwrap().1;
        let dashed_marker = |m: Marker| m.with_line_style(LineStyle::Dashed);
        let dashed_shape = |s: Shape| s.with_line_style(LineStyle::Dashed);
        let dashed_roi = |roi: Roi| {
            let mut r = ManagedRoi::new(roi);
            r.line_style = RoiLineStyle::Dashed;
            r.editable = false;
            r.seq = DrawSeq::stamped(0);
            r
        };
        let (h, v) = ([true, false], [false, true]);
        let cases = [
            (vec![dashed_marker(Marker::hline(0.5))], vec![], vec![], h),
            (vec![dashed_marker(Marker::vline(0.5))], vec![], vec![], v),
            (
                vec![],
                vec![dashed_shape(Shape::hlines(vec![0.5]))],
                vec![],
                h,
            ),
            (
                vec![],
                vec![dashed_shape(Shape::vlines(vec![0.5]))],
                vec![],
                v,
            ),
            (vec![], vec![], vec![dashed_roi(Roi::HLine { y: 0.5 })], h),
            (vec![], vec![], vec![dashed_roi(Roi::VLine { x: 0.5 })], v),
            (
                vec![],
                vec![],
                vec![dashed_roi(Roi::Cross { center: (0.5, 0.5) })],
                [true, true],
            ),
        ];
        for (i, (markers, shapes, rois, [horizontal, vertical])) in cases.into_iter().enumerate() {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw_overlay_items(
                    ui.painter(),
                    &t,
                    None,
                    &OverlayItems {
                        shapes: &[],
                        lines: &[],
                        markers: &markers,
                        rois: &rois,
                        look: BackendLook::OpenGl,
                        frame: Rect::ZERO,
                        data_foreground: egui::Color32::BLACK,
                    },
                    Color32::WHITE,
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                );
                draw_shapes_from(
                    ui.painter(),
                    Rect::ZERO,
                    &t,
                    &shapes,
                    false,
                    egui::Color32::BLACK,
                );
            });
            // The line through the area centre runs along the pixel row or
            // column there; the pixels at the crossing are on both.
            let centre = (area.center().x as i32, area.center().y as i32);
            let (mut xs, mut ys) = (Vec::new(), Vec::new());
            for ((x, y), _) in line_pixels(&out) {
                match ((x - centre.0).abs() < 3, (y - centre.1).abs() < 3) {
                    (false, true) => xs.push(x),
                    (true, false) => ys.push(y),
                    _ => {}
                }
            }
            assert_eq!(!xs.is_empty(), horizontal, "case {i}");
            assert_eq!(!ys.is_empty(), vertical, "case {i}");
            for at in xs.iter().chain(&ys) {
                let phase = (*at as f32 + 0.5).rem_euclid(on + off);
                assert!(phase < on, "case {i}: dash at {at}");
            }
            for s in &out.shapes {
                if matches!(s.shape, egui::Shape::Mesh(_)) {
                    assert!(area.contains_rect(s.clip_rect), "case {i}: unclipped");
                }
            }
        }
    }

    /// A highlighted ROI is drawn at 2 pt (silx `_roi_base.py:251`).
    #[test]
    fn a_selected_roi_line_is_two_points_wide() {
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let mut m = crate::core::roi::ManagedRoi::new(Roi::HLine { y: 0.5 });
        m.selected = true;
        let ctx = egui::Context::default();
        crate::core::items::set_dots_per_inch(&ctx, 101.6);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_rois(
                ui.painter(),
                &t,
                std::slice::from_ref(&m),
                Color32::RED,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
            )
        });
        // 2.82 px, drawn as 2.875.
        let sum = column_sum(&line_pixels(&out), 100);
        assert!((sum - 2.875).abs() < 0.15, "{sum}");
    }

    use super::*;
    use crate::test_util::HeadlessRun;

    /// silx lays the x ticks over the frame-line span, data width + 1 device px
    /// (GLPlotFrame.py:907-911, `_PlotAxis.py:452`): 481 px for 0..10 over 480 px
    /// gives 7 ticks, step 1, and tick `v` sits at `left - 0.5 + v/10 * 481`.
    #[test]
    fn ticks_span_the_frame_lines_not_the_data_width() {
        let t = Transform::new(
            0.0,
            10.0,
            0.0,
            10.0,
            Rect::from_min_size(pos2(47.0, 20.0), egui::vec2(480.0, 300.0)),
        );
        let (xticks, _) = axis_tick_lists(
            &t,
            None,
            None,
            TickMode::Numeric,
            TimeZone::Utc,
            0.0,
            &egui::Context::default(),
        );
        assert_eq!(xticks.ticks.len(), 11, "step 1 over 0..10");
        assert!((tick_x(&t, 1.0, 1.0) - (46.5 + 48.1)).abs() < 1e-3);
        assert!((tick_x(&t, 10.0, 1.0) - (527.5)).abs() < 1e-3);
        assert!((tick_y(&t, 10.0, 2.0) - (20.0 - 0.25)).abs() < 1e-3);
    }

    /// The 8C demo's live XAFS plot, 197 px over 1.465..3.525: silx's three
    /// ticks step by 2 and leave only 2 inside, so the axis takes the next finer
    /// step, 1. x, y, and the y2 and extra axes' path alike.
    #[test]
    fn an_axis_keeps_at_least_two_tick_labels() {
        let (lo, hi) = (1.465, 3.525);
        let area = Rect::from_min_size(pos2(95.0, 26.0), egui::vec2(197.0, 197.0));
        let t = Transform::new(lo, hi, lo, hi, area);
        let labels = |ticks: &AxisTicks| -> Vec<String> {
            ticks.ticks.iter().map(|(_, s)| s.clone()).collect()
        };
        let ctx = egui::Context::default();
        let (x, y) = axis_tick_lists(&t, None, None, TickMode::Numeric, TimeZone::Utc, 0.0, &ctx);
        let side = axis_ticks(
            &t.y,
            y_tick_count(None, area.height(), 1.0, 96.0),
            axis_length_in(area.height(), 1.0, 96.0),
        );
        for (axis, ticks) in [("x", x), ("y", y), ("y2 and extra", side)] {
            assert_eq!(labels(&ticks), ["2", "3"], "{axis}");
        }
    }

    /// silx counts ticks from the logical length over the logical dpi (the dpr
    /// cancels, `_PlotAxis.py:452-461`): the same plot draws the same grid at
    /// any pixels_per_point.
    #[test]
    fn grid_ticks_do_not_depend_on_pixels_per_point() {
        let grid_lines_at = |ppp: f32| {
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.viewports
                .entry(raw.viewport_id)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let out = ctx.run_headless(raw, |ui| {
                assert_eq!(ui.ctx().pixels_per_point(), ppp);
                let t = Transform::new(
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0)),
                );
                draw_grid_with_x_tick_mode(
                    ui.painter(),
                    &t,
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                    GraphGrid::Major,
                    None,
                    None,
                    TickMode::Numeric,
                    TimeZone::Utc,
                    0.0,
                );
            });
            out.shapes.len()
        };
        assert_eq!(grid_lines_at(1.0), grid_lines_at(2.0));
    }

    /// silx draws no coordinate readout beside the crosshair (BackendOpenGL
    /// `_renderOverlayGL` draws only the two lines), so the readout box is opt-in.
    #[test]
    fn crosshair_readout_is_drawn_only_when_requested() {
        let texts_with = |readout: bool| {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let t = Transform::new(
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0)),
                );
                draw_crosshair(
                    ui.painter(),
                    &t,
                    pos2(200.0, 100.0),
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                    readout.then_some(CrosshairReadout {
                        x_tick_mode: TickMode::Numeric,
                        x_time_offset: 0.0,
                        x_time_zone: TimeZone::Utc,
                    }),
                    &crate::core::plot::GraphCursor::default(),
                    egui::Color32::BLACK,
                );
            });
            out.shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::epaint::Shape::Text(_)))
                .count()
        };
        assert_eq!(texts_with(false), 0);
        assert_eq!(texts_with(true), 1);
        assert!(!crate::core::plot::Plot::new(0).crosshair_readout);
    }

    /// silx `setGraphCursor(flag, color, linewidth, linestyle)`: the GL backend
    /// draws the two lines with a raw `glLineWidth(linewidth)` (device pixels,
    /// not points) centred on the pixel under the mouse, `+ 0.5`
    /// (BackendOpenGL.py:798-799).
    #[test]
    fn crosshair_uses_cursor_colour_and_device_pixel_width() {
        use crate::core::plot::GraphCursor;
        let ppp = 2.0;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports
            .entry(raw.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(ppp);
        let cyan = Color32::from_rgb(0, 255, 255);
        let out = ctx.run_headless(raw, |ui| {
            let t = Transform::new(
                0.0,
                1.0,
                0.0,
                1.0,
                Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0)),
            );
            draw_crosshair(
                ui.painter(),
                &t,
                pos2(200.0, 100.5),
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                None,
                &GraphCursor {
                    color: cyan.into(),
                    linewidth: 3.0,
                    linestyle: LineStyle::Solid,
                },
                egui::Color32::BLACK,
            );
        });
        let segs: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { points, stroke } => Some((*points, *stroke)),
                _ => None,
            })
            .collect();
        assert_eq!(segs.len(), 2);
        for (_, stroke) in &segs {
            assert_eq!(stroke.color, cyan);
            assert_eq!(stroke.width, 1.5); // 3 device px at ppp 2
        }
        // Device pointer (400, 201) + 0.5, 3 px wide: columns 399-401, rows 200-202.
        let v = segs.iter().find(|(p, _)| p[0].x == p[1].x).unwrap().0;
        assert_eq!(v[0].x, 200.25);
        let h = segs.iter().find(|(p, _)| p[0].y == p[1].y).unwrap().0;
        assert_eq!(h[0].y, 100.75);
    }

    /// The y2 and stacked extra Y axes count their ticks from the axis length
    /// like the left axis (silx `_PlotAxis.py:452-461`), not a fixed 6.
    #[test]
    fn secondary_y_axes_tick_count_follows_axis_length() {
        let ticks_drawn = |height: f32, extra: bool, cap: Option<usize>| {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let t = Transform::new(
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    Rect::from_min_size(pos2(60.0, 20.0), egui::vec2(400.0, height)),
                );
                let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
                if extra {
                    draw_extra_y_ticks(
                        ui.painter(),
                        &t,
                        AxisSide::Right,
                        460.0,
                        500.0,
                        None,
                        &style,
                        cap,
                    );
                } else {
                    draw_y2_ticks(ui.painter(), &t, &style, cap);
                }
            });
            out.shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::epaint::Shape::LineSegment { .. }))
                .count()
        };
        for height in [150.0_f32, 300.0, 900.0] {
            let want = {
                let t = Transform::new(
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    Rect::from_min_size(pos2(60.0, 20.0), egui::vec2(400.0, height)),
                );
                axis_ticks(&t.y, adaptive_n_ticks(f64::from(height) + 1.0, 96.0), 4.0)
                    .ticks
                    .len()
            };
            assert_eq!(
                ticks_drawn(height, false, None),
                want,
                "y2, height {height}"
            );
            // A user-set cap applies to every vertical axis.
            let capped = {
                let t = Transform::new(
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    Rect::from_min_size(pos2(60.0, 20.0), egui::vec2(400.0, height)),
                );
                axis_ticks(&t.y, 2, 4.0).ticks.len()
            };
            assert_eq!(ticks_drawn(height, false, Some(2)), capped, "y2 cap");
            assert_eq!(ticks_drawn(height, true, Some(2)), capped + 1, "extra cap");
            // The extra axis also draws its spine (one vline segment).
            assert_eq!(
                ticks_drawn(height, true, None),
                want + 1,
                "extra, height {height}"
            );
        }
    }

    /// silx marker labels use the default `QFont` of 10 pt (BackendOpenGL.py:1196),
    /// i.e. `points_to_px(10)` logical pixels, not a fixed 11 px.
    #[test]
    fn marker_label_font_is_ten_points() {
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_marker_label(
                ui.painter(),
                &MarkerLabel {
                    attach: pos2(100.0, 100.0),
                    anchor: TextAnchor::default(),
                    text: "hline",
                    color: Color32::BLUE,
                    bg: None,
                    font: None,
                },
                (0.0, 0.0),
            );
        });
        let size = painted_texts(&ctx)
            .first()
            .map(|t| t.galley.job.sections[0].format.font_id.size)
            .expect("label text drawn");
        assert_eq!(size, points_to_px(10.0, 96.0));
    }

    /// silx `Marker.setFont`: the label takes the marker font's size, family
    /// and slant instead of the 10 pt plot font.
    #[test]
    fn marker_label_uses_the_marker_font() {
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_marker_label(
                ui.painter(),
                &MarkerLabel {
                    attach: pos2(100.0, 100.0),
                    anchor: TextAnchor::default(),
                    text: "peak",
                    color: Color32::BLUE,
                    bg: None,
                    font: Some(MarkerFont {
                        size_pt: 18.0,
                        monospace: true,
                        italic: true,
                    }),
                },
                (0.0, 0.0),
            );
        });
        let format = painted_texts(&ctx)
            .first()
            .map(|t| t.galley.job.sections[0].format.clone())
            .expect("label text drawn");
        assert_eq!(format.font_id.size, points_to_px(18.0, 96.0));
        assert_eq!(format.font_id.family, egui::FontFamily::Monospace);
        assert!(format.italics);
    }

    /// The text drawn by the axes, y2 and extra ticks, labels and a marker label,
    /// after the font family is active (egui applies `add_font` next pass).
    fn plot_texts() -> Vec<std::sync::Arc<egui::Galley>> {
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let area = Rect::from_min_max(pos2(60.0, 40.0), pos2(460.0, 320.0));
                let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
                let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
                let p = ui.painter();
                draw_axes(p, &t, &style, None, None);
                draw_y2_ticks(p, &t, &style, None);
                draw_extra_y_ticks(
                    p,
                    &t,
                    AxisSide::Right,
                    480.0,
                    500.0,
                    Some("e"),
                    &style,
                    None,
                );
                let labels = Labels {
                    title: Some("t"),
                    x: Some("x"),
                    y: Some("y"),
                    y2: Some("y2"),
                };
                draw_labels(p, area.expand(50.0), area, &labels, true, &style);
                draw_marker_label(
                    p,
                    &MarkerLabel {
                        attach: pos2(100.0, 100.0),
                        anchor: TextAnchor::default(),
                        text: "m",
                        color: Color32::BLUE,
                        bg: None,
                        font: None,
                    },
                    (0.0, 0.0),
                );
            });
        }
        let texts: Vec<_> = painted_texts(&ctx)
            .iter()
            .map(|t| t.galley.clone())
            .collect();
        assert!(texts.len() >= 10, "{} texts", texts.len());
        texts
    }

    /// silx's left axis runs at `margins.left - 0.5` and the Y title's quad
    /// ends on `int()` of that x plus `-3 * left // 4`
    /// (`GLPlotFrame.py:596,910`, `_PlotAxis.getVerticesAndLabels`).
    #[test]
    fn y_title_hangs_from_the_half_pixel_left_axis() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0));
        let area = Rect::from_min_max(pos2(100.0, 60.0), pos2(700.0, 500.0));
        let ctx = egui::Context::default();
        let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
        let labels = Labels {
            y: Some("Rows"),
            ..Default::default()
        };
        let mut right = None;
        for _ in 0..3 {
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw_labels(ui.painter(), full, area, &labels, false, &style);
            });
            right = out.shapes.into_iter().find_map(|s| match s.shape {
                egui::epaint::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                    Some(m.calc_bounds().right())
                }
                _ => None,
            });
        }
        assert_eq!(right, Some(100.0 - 75.0 - 1.0));
    }

    /// silx puts the main title's bottom at `margins.top - 5`
    /// (`GLPlotFrame.py:335`), the data area's top edge less 5 px, centred on the
    /// plot; its quad keeps one blank row under the ink.
    #[test]
    fn title_bottom_sits_five_px_above_the_plot_area() {
        let area = Rect::from_min_max(pos2(120.0, 60.0), pos2(720.0, 510.0));
        let ctx = egui::Context::default();
        let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
        let labels = Labels {
            title: Some("T"),
            x: None,
            y: None,
            y2: None,
        };
        for _ in 0..2 {
            // The bundled font registers on the first pass.
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw_labels(
                    ui.painter(),
                    area.expand(60.0),
                    area,
                    &labels,
                    false,
                    &style,
                );
            });
        }
        let t = painted_texts(&ctx).into_iter().next().unwrap();
        let (ink, _) = ink_box(&t);
        assert_eq!(ink.bottom(), area.top() - 5.0 - 1.0);
        let (quad_left, quad_right) = quad_span(&t, Raster::Plain);
        let width = quad_right - quad_left;
        assert_eq!(quad_left, area.center().x + (-width / 2.0).floor());
    }

    /// silx skips a marker whose coordinate is invalid on its axis scale
    /// (BackendOpenGL.py:627, `axis_scale.isValid`). On a log axis 0 maps to NaN,
    /// which no `<`/`>` range test rejects.
    #[test]
    fn line_markers_at_zero_on_a_log_axis_are_not_drawn() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
        let mut t = Transform::new(1.0, 100.0, 1.0, 100.0, area);
        t.x.scale = Scale::Log10;
        t.y.scale = Scale::Log10;
        for (marker, want_drawn) in [
            (Marker::hline(0.0), false),
            (Marker::vline(0.0), false),
            (Marker::hline(10.0), true),
        ] {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw_markers(
                    ui.painter(),
                    &t,
                    None,
                    std::slice::from_ref(&marker),
                    egui::Color32::BLACK,
                );
            });
            assert_eq!(!out.shapes.is_empty(), want_drawn, "{:?}", marker.kind);
        }
        // The HLine / VLine shapes take the same range test.
        for (shape, want_drawn) in [
            (Shape::hlines(vec![0.0]), false),
            (Shape::vlines(vec![0.0]), false),
            (Shape::hlines(vec![10.0]), true),
            (Shape::vlines(vec![10.0]), true),
        ] {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let shapes = std::slice::from_ref(&shape);
                draw_shapes_from(
                    ui.painter(),
                    Rect::ZERO,
                    &t,
                    shapes,
                    false,
                    egui::Color32::BLACK,
                );
            });
            assert_eq!(!out.shapes.is_empty(), want_drawn, "{:?}", shape.kind);
        }
    }

    /// The row count of silx's `rasterMathText` images, logged from a real
    /// plot2d_image run at 101.6 dpi (`Text2D.render` `tex` shapes). Widths are
    /// listed only where egui's ink agrees: "label", "Ag", "xmark" and the
    /// tick "0" come out one column off silx's hinted ink.
    #[test]
    fn text_images_have_silx_row_counts() {
        let ctx = egui::Context::default();
        crate::core::items::set_dots_per_inch(&ctx, 101.6);
        let mut got = Vec::new();
        for _ in 0..3 {
            got.clear();
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = plot_font::text_font(ui.ctx());
                for (t, raster) in [
                    ("label", Raster::Plain),
                    ("Ag", Raster::Plain),
                    ("xmark", Raster::Plain),
                    ("ymark", Raster::Plain),
                    ("Columns", Raster::Plain),
                    ("Rows", Raster::Plain),
                    ("0", Raster::Math),
                    ("50", Raster::Math),
                    ("100", Raster::Math),
                ] {
                    let g = ui
                        .painter()
                        .layout_no_wrap(t.into(), font.clone(), Color32::WHITE);
                    let i = TextImage::of(ui.painter(), &g, raster).expect("ink");
                    got.push((t, i.height, i.width));
                }
            });
        }
        let rows = [15.0, 16.0, 15.0, 17.0, 15.0, 15.0, 14.0, 14.0, 14.0];
        for (g, r) in got.iter().zip(rows) {
            assert_eq!(g.1, r, "{} rows", g.0);
        }
        for (t, w) in [
            ("label", 35.0),
            ("Ag", 19.0),
            ("xmark", 46.0),
            ("ymark", 46.0),
            ("Columns", 63.0),
            ("Rows", 37.0),
            ("0", 9.0),
            ("50", 18.0),
            ("100", 27.0),
        ] {
            let g = got.iter().find(|g| g.0 == t).unwrap();
            assert_eq!(g.2, w, "{t} columns");
        }
    }

    /// A point marker without a symbol draws only its text. silx puts a
    /// `Text2D` quad at the point + 3 device px (BackendOpenGL.py:491, 710-727)
    /// and the glyphs sit `int(4 * dpr)` device px inside that quad
    /// (GLText.py `Text2D.render`, `_TEXT_MARKER_PADDING`).
    #[test]
    fn symbol_less_point_marker_draws_only_its_text() {
        for ppp in [1.0_f32, 2.0] {
            let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
            let t = Transform::new(0.0, 10.0, 0.0, 10.0, area);
            let marker = Marker::point(5.0, 5.0).with_symbol(None).with_text("label");
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.viewports
                .entry(raw.viewport_id)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let _ = ctx.run_headless(raw, |ui| {
                draw_markers(
                    ui.painter(),
                    &t,
                    None,
                    std::slice::from_ref(&marker),
                    egui::Color32::BLACK,
                );
            });
            let at = snap_pos(t.data_to_pixel(5.0, 5.0), ppp);
            // silx rasterises the label (plain text) into an image with one
            // blank column before the ink and the baseline
            // `text_rows` below its top, inset by the quad padding.
            let em = points_to_px(10.0, 96.0) * ppp;
            let to_baseline = plot_font::text_rows(Raster::Plain, "label", em, 96.0)
                .baseline
                .round();
            let want_baseline = at.y + (3.0 + 4.0 * ppp + to_baseline) / ppp;
            let want_x = at.x + (3.0 + 4.0 * ppp + 1.0) / ppp;
            let texts = painted_texts(&ctx);
            assert_eq!(texts.len(), 1);
            let (ink, baseline) = ink_box(&texts[0]);
            assert!(
                (ink.left() - want_x).abs() < 1e-3,
                "ppp {ppp}: x {}",
                ink.left()
            );
            assert!(
                (baseline - want_baseline).abs() < 1e-3,
                "ppp {ppp}: baseline {baseline} vs {want_baseline}"
            );
        }
    }

    /// silx rasterises marker text with `text.strip("\n")`
    /// (`utils/matplotlib.py rasterMathText`), so the ColormapDialog's
    /// `"\n\nMax"` draws as "Max": a newline is never a glyph.
    #[test]
    fn marker_text_drops_its_leading_and_trailing_newlines() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
        let t = Transform::new(0.0, 10.0, 0.0, 10.0, area);
        let marker = Marker::vline(5.0).with_text("\n\nMax\n");
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_markers(
                ui.painter(),
                &t,
                None,
                std::slice::from_ref(&marker),
                egui::Color32::BLACK,
            );
        });
        let texts: Vec<String> = painted_texts(&ctx)
            .iter()
            .map(|tx| tx.galley.text().to_owned())
            .collect();
        assert_eq!(texts, ["Max"]);
    }

    #[test]
    fn matplotlib_marker_text_sits_on_the_agg_baseline_whatever_its_glyphs() {
        for text in ["\n\nMax", "\n\nxxx"] {
            let (texts, _) = matplotlib_vline(text);
            let row = &texts[0].galley.rows[0];
            let baseline = texts[0].pos.y + row.pos.y + row.glyphs[0].pos.y;
            let want = 105.0_f32 + 1.0 + 3.0 + 45.281;
            assert!((baseline - want).abs() < 1e-3, "{text:?}: {baseline}");
        }
    }

    /// The text shapes and the `(left, alpha)` line columns of a matplotlib
    /// vline marker at x = 31.7 on the ColormapDialog histogram area.
    fn matplotlib_vline(text: &str) -> (Vec<TextShape>, Vec<(f32, u8)>) {
        let area = Rect::from_min_max(pos2(32.0, 105.0), pos2(342.0, 305.0));
        let t = Transform::new(0.0, 310.0, 0.0, 10.0, area);
        let marker = Marker::vline(31.7).with_text(text);
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_overlay_items(
                ui.painter(),
                &t,
                None,
                &OverlayItems {
                    shapes: &[],
                    lines: &[],
                    markers: std::slice::from_ref(&marker),
                    rois: &[],
                    look: BackendLook::Matplotlib,
                    frame: Rect::ZERO,
                    data_foreground: egui::Color32::BLACK,
                },
                Color32::WHITE,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
            );
        });
        let mut columns = Vec::new();
        for s in &out.shapes {
            if let egui::epaint::Shape::Mesh(m) = &s.shape
                && m.texture_id == egui::TextureId::default()
            {
                for q in m.vertices.chunks(4) {
                    let x0 = q.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
                    columns.push((x0, q[0].color.a()));
                }
            }
        }
        columns.sort_by(|a, b| a.0.total_cmp(&b.0));
        (painted_texts(&ctx), columns)
    }

    /// A marker of silx's matplotlib backend (the ColormapDialog histogram,
    /// whose PlotWidget takes the default backend): a 1 pt line at 100 dpi
    /// (1.39 px, antialiased, centred on its pixel), text at pixel offset
    /// (5, 3) below `ymax - 1 %` of the half span in 10 pt (13.89 px) with
    /// every `\n` a line.
    #[test]
    fn matplotlib_marker_draws_line_and_text_as_the_agg_backend() {
        let (texts, columns) = matplotlib_vline("\n\nMax");
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].galley.text(), "Max");
        let pen = texts[0].pos.x + texts[0].galley.rows[0].glyphs[0].pos.x;
        assert!((pen - 68.7).abs() < 1e-3, "pen {pen}");
        assert!(
            (texts[0].galley.job.sections[0].format.font_id.size - 100.0 / 72.0 * 10.0).abs()
                < 1e-3
        );
        assert_eq!(columns, [(62.0, 50), (63.0, 255), (64.0, 50)]);
    }

    /// The red channel silx's matplotlib backend leaves of a blue "\n\nMax" on
    /// white, from the ColormapDialog histogram: the label's pen is at (284,
    /// 49.28) on a canvas at (32, 105).
    #[test]
    fn matplotlib_marker_text_has_the_agg_pixels() {
        #[rustfmt::skip]
        let silx: [(usize, [u8; 26]); 3] = [
            (146, [255, 255, 255, 95, 69, 30, 181, 255, 255, 201, 16, 83, 71, 255, 255, 146, 71, 71, 90, 146, 250, 255, 255, 234, 77, 183]),
            (153, [255, 255, 255, 95, 71, 255, 255, 255, 255, 255, 255, 91, 71, 255, 255, 130, 7, 60, 29, 70, 8, 175, 255, 227, 17, 143]),
            (154, [255, 255, 255, 210, 204, 255, 255, 255, 255, 255, 255, 209, 204, 255, 255, 255, 225, 190, 215, 255, 187, 233, 255, 220, 186, 254]),
        ];
        let area = Rect::from_min_max(pos2(32.0, 105.0), pos2(342.0, 305.0));
        let t = Transform::new(0.0, 310.0, 0.0, 10.0, area);
        let marker = Marker::vline(279.0).with_text("\n\nMax");
        let ctx = egui::Context::default();
        // `run_headless` drops the texture uploads this test reads.
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            draw_matplotlib_vline(
                ui.painter(),
                area,
                t.data_to_pixel(279.0, 0.0).x,
                &marker,
                marker.color.resolve(egui::Color32::BLACK),
            );
        });
        let (id, quad) = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                    Some((m.texture_id, m.calc_bounds()))
                }
                _ => None,
            })
            .expect("the label is a texture");
        let image = out
            .textures_delta
            .set
            .iter()
            .filter(|(set, _)| **set == id)
            .flat_map(|(_, deltas)| deltas.iter())
            .map(|delta| {
                let egui::ImageData::Color(image) = &delta.image;
                image.clone()
            })
            .next()
            .expect("uploaded this pass");
        out.textures_delta.clear();
        for (y, want) in silx {
            for (x, want) in (314..).zip(want) {
                let (c, r) = (x as f32 - quad.left(), y as f32 - quad.top());
                let inside = c >= 0.0 && r >= 0.0 && c < quad.width() && r < quad.height();
                let alpha = if inside {
                    image[(c as usize, r as usize)].a()
                } else {
                    0
                };
                let red = 255 - alpha;
                assert!(red.abs_diff(want) <= 2, "({x}, {y}): {red} vs {want}");
            }
        }
    }

    /// Left and right edge of silx's text image for a text shape: the ink
    /// box shifted by the columns before the ink, `width` wide.
    fn quad_span(t: &TextShape, raster: Raster) -> (f32, f32) {
        let (ink, _) = ink_box(t);
        let em = plot_font::text_px(96.0);
        let c = plot_font::text_columns(raster, t.galley.text(), em, 96.0).unwrap();
        let left = ink.left() - c.ink_x;
        (left, left + c.width)
    }

    /// The ink box of a text shape, from its glyphs' bitmaps, and the baseline.
    fn ink_box(t: &TextShape) -> (Rect, f32) {
        let mut ink: Option<Rect> = None;
        let mut baseline = 0.0;
        for g in t.galley.rows.iter().flat_map(|r| r.row.glyphs.iter()) {
            if g.uv_rect.is_nothing() {
                continue;
            }
            baseline = t.pos.y + g.pos.y;
            let r = Rect::from_min_size(t.pos + g.pos.to_vec2() + g.uv_rect.offset, g.uv_rect.size);
            ink = Some(ink.map_or(r, |i| i.union(r)));
        }
        (ink.expect("inked text"), baseline)
    }

    /// silx's `Text2D` quad is the ink with one blank column either side
    /// (`rasterMathText`) and sits on `int(anchor)`, the anchor being 5 px from
    /// the frame line (`_PlotAxis.getVerticesAndLabels`: `x = xPixel -
    /// xTickLength`): a right-aligned label's ink ends 2 px short of it, a
    /// left-aligned one starts 1 px past it, and a top-aligned label's baseline
    /// is [`plot_font::text_rows`] below it. The frame line is the pixel outside the
    /// data area on the left and top, the area's own edge pixel on the right
    /// and bottom.
    #[test]
    fn tick_labels_are_quads_five_px_from_the_frame_line() {
        let area = Rect::from_min_max(pos2(100.0, 20.0), pos2(460.0, 320.0));
        let texts = |draw: &dyn Fn(&Painter, &Transform, &Style)| {
            let ctx = egui::Context::default();
            let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
            let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw(ui.painter(), &t, &style)
            });
            // The bundled font registers on the first pass.
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw(ui.painter(), &t, &style)
            });
            painted_texts(&ctx)
        };
        let em = plot_font::text_px(96.0);
        let to_baseline = plot_font::text_rows(Raster::Math, "0", em, 96.0)
            .baseline
            .round();
        let all = texts(&|p, t, s| draw_axes(p, t, s, None, None));
        let (x_labels, y_labels): (Vec<_>, Vec<_>) =
            all.iter().partition(|t| t.pos.y > area.bottom());
        assert!(!x_labels.is_empty() && !y_labels.is_empty());
        for t in &x_labels {
            let (_, baseline) = ink_box(t);
            assert_eq!(
                baseline,
                (area.bottom() + TICK_LENGTH).trunc() + to_baseline
            );
        }
        for t in &y_labels {
            assert_eq!(
                quad_span(t, Raster::Math).1,
                area.left() - 1.0 - TICK_LENGTH
            );
        }
        let y2 = texts(&|p, t, s| draw_y2_ticks(p, t, s, None));
        assert!(!y2.is_empty());
        for t in &y2 {
            assert_eq!(quad_span(t, Raster::Math).0, area.right() + TICK_LENGTH);
        }
        for (side, base) in [(AxisSide::Right, 480.0), (AxisSide::Left, 80.0)] {
            let e = texts(&|p, t, s| draw_extra_y_ticks(p, t, side, base, base, None, s, None));
            assert!(!e.is_empty());
            for t in &e {
                let (left, right) = quad_span(t, Raster::Math);
                match side {
                    AxisSide::Right => assert_eq!(left, base + TICK_LENGTH),
                    AxisSide::Left => assert_eq!(right, base - TICK_LENGTH),
                }
            }
        }
    }

    /// silx strokes the frame, axis and tick marks with `glLineWidth(1)` (device
    /// pixels, GLPlotFrame.py:372); a tick is 5 * devicePixelRatio device pixels
    /// long, i.e. 5 logical px (GLPlotFrame.py:70, _PlotAxis.py:224), and sits on
    /// the truncated tick pixel like the grid.
    #[test]
    fn frame_and_tick_marks_are_one_device_pixel_and_five_logical_long() {
        let ppp = 2.0;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports
            .entry(raw.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(ppp);
        let out = ctx.run_headless(raw, |ui| {
            let area = Rect::from_min_max(pos2(60.3, 20.3), pos2(460.3, 320.3));
            let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
            let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
            let p = ui.painter();
            draw_axes(p, &t, &style, None, None);
            draw_y2_ticks(p, &t, &style, None);
            draw_extra_y_ticks(p, &t, AxisSide::Right, 480.3, 500.0, None, &style, None);
        });
        let (mut ticks, mut frames) = (0, 0);
        for s in &out.shapes {
            match &s.shape {
                egui::epaint::Shape::Rect(r) => {
                    frames += 1;
                    assert_eq!(r.stroke.width, 1.0 / ppp);
                }
                egui::epaint::Shape::LineSegment { points, stroke } => {
                    assert_eq!(stroke.width, 1.0 / ppp);
                    let d = points[1] - points[0];
                    if d.x == 0.0 && d.y > 100.0 {
                        continue; // the extra axis' spine
                    }
                    ticks += 1;
                    assert!((d.length() - 5.0).abs() < 1e-3, "{points:?}");
                    // Along the axis the mark is on `floor(v) + 0.5` device px.
                    let along = if d.x == 0.0 { points[0].x } else { points[0].y };
                    assert_eq!((along * ppp).fract(), 0.5, "{points:?}");
                }
                _ => {}
            }
        }
        assert_eq!(frames, 1);
        assert!(ticks >= 12, "{ticks} tick marks");
    }

    /// silx tick marks start on the frame line and point into the data area:
    /// x `(0, -5)`, y `(5, 0)`, y2 `(-5, 0)` times dpr (GLPlotFrame.py:442,460,475,
    /// `_PlotAxis.py:223-246`).
    #[test]
    fn tick_marks_point_into_the_data_area() {
        for ppp in [1.0_f32, 2.0] {
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.viewports
                .entry(raw.viewport_id)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
            let one = 1.0 / ppp;
            let segs = |f: &dyn Fn(&Painter, &Transform, &Style)| {
                let out = ctx.run_headless(raw.clone(), |ui| {
                    let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
                    f(
                        ui.painter(),
                        &t,
                        &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                    );
                });
                out.shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::epaint::Shape::LineSegment { points, .. } => Some(*points),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let main = segs(&|p, t, s| draw_axes(p, t, s, None, None));
            let xt: Vec<_> = main.iter().filter(|p| p[0].x == p[1].x).collect();
            let yt: Vec<_> = main.iter().filter(|p| p[0].y == p[1].y).collect();
            assert!(!xt.is_empty() && !yt.is_empty());
            for p in xt {
                assert_eq!(
                    (p[0].y, p[1].y),
                    (area.bottom() + one, area.bottom() + one - 5.0)
                );
            }
            for p in yt {
                assert_eq!(
                    (p[0].x, p[1].x),
                    (area.left() - one, area.left() - one + 5.0)
                );
            }
            for p in segs(&|p, t, s| draw_y2_ticks(p, t, s, None)) {
                assert_eq!(
                    (p[0].x, p[1].x),
                    (area.right() + one, area.right() + one - 5.0)
                );
            }
        }
    }

    /// A one-pixel GL line exactly on a pixel boundary lights the column before
    /// it (vertical) or the row after it (horizontal, y down).
    #[test]
    fn axis_aligned_lines_follow_the_gl_tie_rule() {
        assert_eq!(vline_pos(240.0, 1.0), 239.5);
        assert_eq!(vline_pos(240.3, 1.0), 240.5);
        assert_eq!(hline_pos(240.0, 1.0), 240.5);
        assert_eq!(hline_pos(240.3, 1.0), 240.5);
        assert_eq!(vline_pos(120.0, 2.0), 239.5 / 2.0);
    }

    /// silx draws the crosshair at the device pointer `+ 0.5` with a raw
    /// `glLineWidth` (BackendOpenGL.py:798-818): the pointer is not snapped to a
    /// logical pixel, and a wide line on a pixel boundary follows GL's tie rule.
    #[test]
    fn crosshair_covers_the_gl_pixels_of_the_device_pointer() {
        let ppp = 2.0;
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let lines = |pos: Pos2| {
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.viewports
                .entry(raw.viewport_id)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let cursor = GraphCursor {
                linewidth: 3.0,
                ..GraphCursor::default()
            };
            let out = ctx.run_headless(raw, |ui| {
                let style = Style::new(Color32::WHITE, Color32::from_gray(27), None);
                draw_crosshair(
                    ui.painter(),
                    &t,
                    pos,
                    &style,
                    None,
                    &cursor,
                    egui::Color32::BLACK,
                );
            });
            let (mut cols, mut rows) = (None, None);
            for s in &out.shapes {
                if let egui::epaint::Shape::LineSegment { points, stroke } = &s.shape {
                    // (first device pixel, count)
                    if points[0].x == points[1].x {
                        cols = Some(((points[0].x - stroke.width / 2.0) * ppp, stroke.width * ppp));
                    } else {
                        rows = Some(((points[0].y - stroke.width / 2.0) * ppp, stroke.width * ppp));
                    }
                }
            }
            (cols.unwrap(), rows.unwrap())
        };
        // Pointer at device (698, 231): centre 698.5 / 231.5 is a pixel centre.
        assert_eq!(lines(pos2(349.0, 115.5)), ((697.0, 3.0), (230.0, 3.0)));
        // Pointer at device (698.5, 230.5): centre 699 / 231 is a boundary; the
        // column interval is [c-1.5, c+1.5), the row one (c-1.5, c+1.5].
        assert_eq!(lines(pos2(349.25, 115.25)), ((697.0, 3.0), (230.0, 3.0)));
    }

    /// silx stacks every overlay item (shapes, lines, markers, ROIs) in one
    /// list by z, then insertion order (not construction order, not by kind).
    #[test]
    fn overlay_items_draw_in_insertion_order_across_kinds() {
        let red = Color32::from_rgb(255, 0, 0);
        let blue = Color32::from_rgb(0, 0, 255);
        let green = Color32::from_rgb(0, 255, 0);
        // Built in the reverse of the order they are added below.
        let marker_b = Marker::hline(0.5).with_color(green);
        let shape = Shape::rectangle(0.1, 0.1, 0.9, 0.9)
            .with_color(blue)
            .with_overlay(true);
        let marker_a = Marker::vline(0.5).with_color(red);
        let mut plot = crate::core::plot::Plot::new(0);
        plot.add_marker(marker_a);
        plot.add_shape(shape);
        plot.add_marker(marker_b);
        let t = Transform::new(
            0.0,
            1.0,
            0.0,
            1.0,
            Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0)),
        );
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_overlay_items(
                ui.painter(),
                &t,
                None,
                &OverlayItems {
                    shapes: &plot.shapes,
                    lines: &[],
                    markers: &plot.markers,
                    rois: &[],
                    look: BackendLook::OpenGl,
                    frame: Rect::ZERO,
                    data_foreground: egui::Color32::BLACK,
                },
                Color32::WHITE,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
            );
        });
        let colours: Vec<Color32> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { stroke, .. } => Some(stroke.color),
                egui::epaint::Shape::Path(p) => match &p.stroke.color {
                    egui::epaint::ColorMode::Solid(c) => Some(*c),
                    _ => None,
                },
                egui::Shape::Mesh(m) => m.vertices.first().map(|v| v.color.to_opaque()),
                _ => None,
            })
            .collect();
        // Each edge of the rectangle is its own segment.
        let mut colours = colours;
        colours.dedup();
        assert_eq!(colours, vec![red, blue, green]);
    }

    /// A tick without a label (log sub-ticks) is half as long
    /// (`_PlotAxis.py:227-228`, `tickScale = 0.5`).
    #[test]
    fn unlabeled_log_ticks_are_half_length() {
        let ctx = egui::Context::default();
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let log = Axis {
            min: 1.0,
            max: 100.0,
            scale: Scale::Log10,
            inverted: false,
        };
        let t = Transform::with_axes(log, Axis::linear(0.0, 1.0), area);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_axes(
                ui.painter(),
                &t,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                None,
                None,
            );
        });
        let lens: Vec<f32> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::LineSegment { points, .. } if points[0].x == points[1].x => {
                    Some((points[1].y - points[0].y).abs())
                }
                _ => None,
            })
            .collect();
        let half = lens.iter().filter(|l| (**l - 2.5).abs() < 1e-3).count();
        let full = lens.iter().filter(|l| (**l - 5.0).abs() < 1e-3).count();
        assert_eq!(full, 3, "{lens:?}"); // 1, 10, 100
        assert_eq!(half, minor_ticks(&t.x).len(), "{lens:?}");
    }

    /// y2 and extra axes draw their unlabeled log sub-ticks half length too.
    #[test]
    fn unlabeled_log_ticks_are_half_length_on_y2_and_extra_axes() {
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let log = Axis {
            min: 1.0,
            max: 100.0,
            scale: Scale::Log10,
            inverted: false,
        };
        let t = Transform::with_axes(Axis::linear(0.0, 1.0), log, area);
        let lens = |draw: &dyn Fn(&Painter, &Transform, &Style)| {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw(
                    ui.painter(),
                    &t,
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                )
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    // The outline is a GL line of 1.33 px; the handles are 1.5 px.
                    egui::epaint::Shape::LineSegment { points, stroke }
                        if stroke.width == 1.0 && points[0].y == points[1].y =>
                    {
                        Some((points[1].x - points[0].x).abs())
                    }
                    _ => None,
                })
                .collect::<Vec<f32>>()
        };
        let n_minor = minor_ticks(&t.y).len();
        assert!(n_minor > 0);
        for l in [
            lens(&|p, t, s| draw_y2_ticks(p, t, s, None)),
            lens(&|p, t, s| draw_extra_y_ticks(p, t, AxisSide::Right, 480.0, 500.0, None, s, None)),
            lens(&|p, t, s| draw_extra_y_ticks(p, t, AxisSide::Left, 40.0, 20.0, None, s, None)),
        ] {
            let half = l.iter().filter(|v| (**v - 2.5).abs() < 1e-3).count();
            assert_eq!(half, n_minor, "{l:?}");
        }
    }

    /// silx draws every plot text in DejaVu Sans (BackendOpenGL.py:1187): tick
    /// labels of all axes, axis labels, title and marker labels.
    #[test]
    fn plot_text_uses_the_dejavu_family() {
        for g in plot_texts() {
            assert_eq!(
                g.job.sections[0].format.font_id.family,
                crate::widget::plot_font::family()
            );
        }
    }

    /// The same text is 10 pt, silx's default `QFont` (BackendOpenGL.py:1196); the
    /// title uses the axes font too (GLPlotFrame.py:339).
    #[test]
    fn plot_text_is_ten_points() {
        for g in plot_texts() {
            assert_eq!(
                g.job.sections[0].format.font_id.size,
                points_to_px(10.0, 96.0)
            );
        }
    }

    /// silx draws the grid with `glLineWidth(1)` (device pixels) through vertices
    /// at `int(dataToPixel)`; a one-pixel GL line on the integer coordinate `X`
    /// lands on pixel `X - 1` (GLPlotFrame.py:372, 758).
    #[test]
    fn grid_lines_are_one_device_pixel_on_the_truncated_pixel() {
        let ppp = 2.0;
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports
            .entry(raw.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(ppp);
        let out = ctx.run_headless(raw, |ui| {
            let t = Transform::new(
                0.0,
                1.0,
                0.0,
                1.0,
                Rect::from_min_max(pos2(60.3, 20.3), pos2(460.3, 320.3)),
            );
            draw_grid_with_x_tick_mode(
                ui.painter(),
                &t,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                GraphGrid::Major,
                None,
                None,
                TickMode::Numeric,
                TimeZone::Utc,
                0.0,
            );
        });
        let mut n = 0;
        for s in &out.shapes {
            let egui::epaint::Shape::LineSegment { points, stroke } = &s.shape else {
                continue;
            };
            n += 1;
            assert_eq!(stroke.width, 1.0 / ppp);
            let c = if points[0].x == points[1].x {
                points[0].x
            } else {
                points[0].y
            };
            assert_eq!((c * ppp).fract(), 0.5, "line at {c}");
            // A tick on the data-area edge (here data 0 and 1) draws no line:
            // silx puts it on the frame, outside the viewport.
            assert!(
                ![60.3, 460.3, 20.3, 320.3]
                    .iter()
                    .any(|e| (c - e).abs() < 1.0),
                "edge line at {c}"
            );
        }
        assert_eq!(n, 8); // 4 interior ticks per axis (0.2 .. 0.8)
    }

    #[test]
    fn label_cull_drops_overlapping_and_keeps_spaced() {
        let mut c = LabelCull::default();
        assert!(c.admit(0.0, 10.0));
        assert!(!c.admit(8.0, 18.0)); // overlaps the kept span
        assert!(!c.admit(11.0, 21.0)); // clears it but not by GAP
        assert!(c.admit(14.0, 24.0)); // clears GAP
        assert!(!c.admit(20.0, 30.0)); // compares against the last KEPT span
    }

    #[test]
    fn label_cull_handles_descending_runs() {
        // Y labels walk down in data order but up in pixels (or vice versa);
        // admit must work for a monotone run in either direction.
        let mut c = LabelCull::default();
        assert!(c.admit(90.0, 100.0));
        assert!(!c.admit(85.0, 95.0));
        assert!(c.admit(70.0, 80.0));
    }

    /// The meshes a marker sprite paints: egui shapes no larger than one.
    fn sprites(out: &egui::FullOutput) -> Vec<egui::Mesh> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Mesh(mesh) => {
                    let size = mesh.calc_bounds().size();
                    (size.x <= 12.0 && size.y <= 12.0).then(|| (**mesh).clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Check that drawing `m` paints exactly the silx handle markers
    /// `expected`, each a data position and its symbol.
    fn assert_handle_markers(m: &crate::core::roi::ManagedRoi, expected: &[((f64, f64), Symbol)]) {
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let drawn = sprites(&egui::Context::default().run_headless(
            egui::RawInput::default(),
            |ui| {
                draw_rois(
                    ui.painter(),
                    &t,
                    std::slice::from_ref(m),
                    Color32::RED,
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                )
            },
        ));
        let wanted = sprites(&egui::Context::default().run_headless(
            egui::RawInput::default(),
            |ui| {
                for &((x, y), symbol) in expected {
                    let p = snap_pos(overlay_px(ui.painter(), &t, x, y), 1.0);
                    let half = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
                    draw_gl_marker_symbol(ui.painter(), p, symbol, 6.0, half);
                }
            },
        ));
        assert_eq!(drawn.len(), wanted.len(), "{expected:?}");
        for (mesh, marker) in wanted.iter().zip(expected) {
            assert!(drawn.contains(mesh), "no marker {marker:?}");
        }
    }

    /// silx `ArcROI._interactiveModeUpdated`: the weight handle is `"d"`, the
    /// arc handles `"s"` in ThreePointMode and `"o"` in PolarMode, and the
    /// start and end of a closed arc `"x"`.
    #[test]
    fn draw_rois_draws_the_silx_arc_symbols_of_each_mode() {
        use crate::core::roi::ManagedRoi;
        use RoiInteractionMode::{ArcPolar, ArcThreePoint};
        use Symbol::{Circle, Cross, Diamond, Plus, Square};
        let arc = |mode, end_angle: f64| {
            let mut m = ManagedRoi::new(Roi::Arc(ArcGeometry::Circle {
                center: (0.5, 0.5),
                radius: 0.3,
                weight: 0.1,
                start_angle: 0.0,
                end_angle,
            }));
            assert!(m.set_interaction_mode(mode));
            m.editable = true;
            m
        };
        let half = std::f64::consts::PI;
        // start, mid, end, weight, centre
        let open = [(0.8, 0.5), (0.5, 0.8), (0.2, 0.5), (0.5, 0.85), (0.5, 0.5)];
        // A closed arc: end on start, mid opposite, weight a quarter turn on.
        let closed = [(0.8, 0.5), (0.2, 0.5), (0.8, 0.5), (0.5, 0.85), (0.5, 0.5)];
        for (mode, end_angle, at, symbols) in [
            (ArcThreePoint, half, open, [Square, Square, Square]),
            (ArcPolar, half, open, [Circle, Circle, Circle]),
            (ArcThreePoint, 2.0 * half, closed, [Cross, Square, Cross]),
            (ArcPolar, 2.0 * half, closed, [Cross, Circle, Cross]),
        ] {
            let [start, mid, end] = symbols;
            let symbols = [start, mid, end, Diamond, Plus];
            let expected: Vec<_> = at.into_iter().zip(symbols).collect();
            assert_handle_markers(&arc(mode, end_angle), &expected);
        }
    }

    /// silx `ArcROI.handleDragFinished`: the end handles change symbol when
    /// the drag ends, not when the arc closes or opens under it.
    #[test]
    fn draw_rois_keeps_an_arcs_end_symbols_until_the_drag_ends() {
        use crate::core::roi::ManagedRoi;
        use Symbol::{Cross, Diamond, Plus, Square};
        let mut m = ManagedRoi::new(Roi::Arc(ArcGeometry::Circle {
            center: (0.5, 0.5),
            radius: 0.3,
            weight: 0.1,
            start_angle: 0.0,
            end_angle: std::f64::consts::PI,
        }));
        assert!(m.set_interaction_mode(RoiInteractionMode::ArcThreePoint));
        m.editable = true;
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let check = |m: &ManagedRoi, [start, mid, end]: [Symbol; 3]| {
            let expected: Vec<_> = interaction::shown_handles(m)
                .iter()
                .map(|h| (h.pos[0], h.pos[1]))
                .zip([start, mid, end, Diamond, Plus])
                .collect();
            assert_handle_markers(m, &expected);
        };
        let start = crate::core::roi::RoiEdge::Vertex(0);
        // Close the arc, then open it again.
        for (to, during, after) in [
            ((0.2, 0.5), [Square; 3], [Cross, Square, Cross]),
            ((0.5, 0.2), [Cross, Square, Cross], [Square; 3]),
        ] {
            let press = interaction::arc_control_points(&m.roi);
            interaction::roi_apply_edge_drag(&mut m, press, &t, start, to, false);
            check(&m, during);
            interaction::roi_finish_edge_drag(&mut m, start);
            check(&m, after);
        }
    }

    /// silx `BandROI` draws its two width handles as `"d"`.
    #[test]
    fn draw_rois_draws_a_bands_width_handles_as_diamonds() {
        use crate::core::roi::ManagedRoi;
        let mut m = ManagedRoi::new(Roi::Band {
            begin: (0.2, 0.5),
            end: (0.8, 0.5),
            width: 0.2,
        });
        m.editable = true;
        assert_handle_markers(
            &m,
            &[
                ((0.2, 0.5), Symbol::Square),
                ((0.8, 0.5), Symbol::Square),
                ((0.5, 0.6), Symbol::Diamond),
                ((0.5, 0.4), Symbol::Diamond),
                ((0.5, 0.5), Symbol::Plus),
            ],
        );
    }

    /// silx `ArcROI._interactiveModeUpdated`: in translation mode only the mid
    /// handle and the centre remain, both `"+"`.
    #[test]
    fn draw_rois_arc_translation_mode_shows_only_the_mid_and_centre_plus_handles() {
        use crate::core::roi::ManagedRoi;
        let mut m = ManagedRoi::new(Roi::Arc(ArcGeometry::Circle {
            center: (0.5, 0.5),
            radius: 0.3,
            weight: 0.1,
            start_angle: 0.0,
            end_angle: std::f64::consts::PI,
        }));
        assert!(m.set_interaction_mode(RoiInteractionMode::ArcTranslation));
        m.editable = true;
        let mid = (0.5, 0.8);
        assert_handle_markers(&m, &[(mid, Symbol::Plus), ((0.5, 0.5), Symbol::Plus)]);
    }

    /// silx draws no handle on a non-editable ROI, and on an editable
    /// rectangle `"s"` corners around a `"+"` centre (`items/roi.py:524-528`).
    #[test]
    fn draw_rois_draws_the_silx_handle_markers_of_an_editable_roi() {
        use crate::core::roi::ManagedRoi;
        let mut m = ManagedRoi::new(Roi::Rect {
            x: (0.2, 0.6),
            y: (0.2, 0.5),
        });
        m.editable = false;
        assert_handle_markers(&m, &[]);
        m.editable = true;
        assert_handle_markers(
            &m,
            &[
                ((0.2, 0.2), Symbol::Square),
                ((0.6, 0.2), Symbol::Square),
                ((0.2, 0.5), Symbol::Square),
                ((0.6, 0.5), Symbol::Square),
                ((0.4, 0.35), Symbol::Plus),
            ],
        );
    }

    #[test]
    fn draw_rois_draws_a_range_as_silx_line_markers() {
        use crate::core::roi::ManagedRoi;
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        // The positions across the range of everything drawn; each shape must
        // be thin that way (no outline side, fill or handle glyph).
        let lines = |roi: Roi, editable: bool| {
            let upright = matches!(roi, Roi::VRange { .. });
            let mut m = ManagedRoi::new(roi);
            m.editable = editable;
            m.fill = true;
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                draw_rois(
                    ui.painter(),
                    &t,
                    std::slice::from_ref(&m),
                    Color32::RED,
                    &Style::new(Color32::WHITE, Color32::from_gray(27), None),
                )
            });
            let mut at: Vec<f32> = out
                .shapes
                .iter()
                .map(|s| {
                    let r = s.shape.visual_bounding_rect();
                    let across = if upright { r.width() } else { r.height() };
                    assert!(across < 4.0, "not a line along the range: {r:?}");
                    let c = r.center();
                    (if upright { c.x } else { c.y } / 5.0).round() * 5.0
                })
                .collect();
            at.sort_by(f32::total_cmp);
            at.dedup();
            at
        };
        let v = Roi::VRange { x: (0.25, 0.75) };
        assert_eq!(lines(v.clone(), false), [160.0, 360.0]);
        assert_eq!(lines(v, true), [160.0, 260.0, 360.0]);
        let h = Roi::HRange { y: (0.2, 0.6) };
        assert_eq!(lines(h.clone(), false), [140.0, 260.0]);
        assert_eq!(lines(h, true), [140.0, 200.0, 260.0]);
    }

    #[test]
    fn roi_label_style_colours_the_text_and_paints_its_background() {
        use crate::core::roi::ManagedRoi;
        let mut m = ManagedRoi::new(Roi::Rect {
            x: (0.2, 0.6),
            y: (0.2, 0.5),
        });
        m.name = "label".into();
        m.label_color = Some(Color32::BLACK);
        let tint = Color32::from_rgba_unmultiplied(255, 255, 255, 0x60);
        m.label_background = Some(tint);
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_rois(
                ui.painter(),
                &t,
                std::slice::from_ref(&m),
                Color32::RED,
                &Style::new(Color32::WHITE, Color32::from_gray(27), None),
            )
        });
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::epaint::Shape::Rect(r) if r.fill == tint))
        );
        assert!(
            painted_texts(&ctx)
                .iter()
                .any(|t| t.override_text_color == Some(Color32::BLACK)
                    || t.fallback_color == Color32::BLACK)
        );
    }

    #[test]
    fn roi_name_is_plain_text_right_of_and_below_its_label_point() {
        use crate::core::roi::ManagedRoi;
        let mut m = ManagedRoi::new(Roi::Rect {
            x: (0.2, 0.6),
            y: (0.2, 0.5),
        });
        m.name = "Initial ROI".into();
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let ctx = egui::Context::default();
        let bg = Color32::from_gray(27);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            draw_rois(
                ui.painter(),
                &t,
                std::slice::from_ref(&m),
                Color32::RED,
                &Style::new(Color32::WHITE, bg, None),
            )
        });
        // Bottom-left corner of the rectangle on screen.
        let (cx, cy) = (60.0 + 0.2 * 400.0, 320.0 - 0.2 * 300.0);
        let text = painted_texts(&ctx)
            .first()
            .map(|t| t.pos)
            .expect("label text");
        assert!(
            text.x >= cx + 3.0 && text.y >= cy + 3.0,
            "{text:?} vs ({cx}, {cy})"
        );
        assert!(
            !out.shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::epaint::Shape::Rect(r) if r.fill == bg)),
            "silx's ROI label marker has no background"
        );
    }

    #[test]
    fn roi_label_placement_follows_each_silx_marker() {
        let area = Rect::from_min_max(pos2(60.0, 20.0), pos2(460.0, 320.0));
        let t = Transform::new(0.0, 1.0, 0.0, 1.0, area);
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let at = |roi: Roi, editable: bool, t: &Transform| {
                roi_label_placement(ui.painter(), &roi, editable, t)
            };
            assert_eq!(
                at(Roi::HLine { y: 0.5 }, false, &t),
                Some((pos2(460.0, 170.0), TextAnchor::BottomRight))
            );
            assert_eq!(
                at(Roi::VLine { x: 0.5 }, false, &t),
                Some((pos2(260.0, 20.0), TextAnchor::TopLeft))
            );
            let range = Roi::VRange { x: (0.5, 0.25) };
            assert_eq!(
                at(range.clone(), false, &t),
                Some((pos2(160.0, 20.0), TextAnchor::TopLeft))
            );
            assert_eq!(
                at(range, true, &t),
                Some((pos2(210.0, 20.0), TextAnchor::TopLeft))
            );
            let rect = Roi::Rect {
                x: (0.2, 0.6),
                y: (0.2, 0.5),
            };
            assert_eq!(
                at(rect.clone(), false, &t).map(|p| p.1),
                Some(TextAnchor::TopLeft)
            );
            let mut inv = t;
            inv.y.inverted = true;
            assert_eq!(
                at(rect, false, &inv).map(|p| p.1),
                Some(TextAnchor::BottomLeft)
            );
        });
    }

    #[test]
    fn roi_appearance_resolves_color_fallback_and_name() {
        use crate::core::roi::{ManagedRoi, RoiLineStyle};
        let roi = Roi::Point { x: 0.0, y: 0.0 };

        // No override: color falls back to default_color; empty name -> no label.
        let bare = ManagedRoi::new(roi.clone());
        let a = roi_appearance(&bare, Color32::RED);
        assert_eq!(a.color, Some(Color32::RED));
        assert_eq!(a.name, None);
        assert!(!a.selected);
        assert_eq!(a.line_width, Some(1.0));
        assert_eq!(a.line_style, Some(LineStyle::Solid));
        assert_eq!(a.gap_color, None);
        assert_eq!(a.fill, Some(false));

        // Explicit overrides pass through; the per-ROI color wins over default.
        let mut styled = ManagedRoi::new(roi);
        styled.color = Some(Color32::GREEN);
        styled.name = "band".to_string();
        styled.selected = true;
        styled.line_width = 3.5;
        styled.line_style = RoiLineStyle::Dashed;
        styled.gap_color = Some(Color32::BLUE);
        styled.fill = true;
        let b = roi_appearance(&styled, Color32::RED);
        assert_eq!(b.color, Some(Color32::GREEN));
        assert_eq!(b.name, Some("band"));
        assert!(b.selected);
        assert_eq!(b.line_width, Some(3.5));
        assert_eq!(b.line_style, Some(LineStyle::Dashed));
        assert_eq!(b.gap_color, Some(Color32::BLUE));
        assert_eq!(b.fill, Some(true));
    }

    #[test]
    fn colorbar_label_center_stays_within_bar() {
        // Interior tick: unchanged (the clamp is a no-op).
        assert_eq!(clamp_label_center(50.0, 0.0, 100.0, 7.0), 50.0);
        // vmin at the bottom edge: nudged up by half the label height so the
        // full glyph fits above the bar bottom instead of overhanging.
        assert_eq!(clamp_label_center(100.0, 0.0, 100.0, 7.0), 93.0);
        // vmax at the top edge: nudged down by half the label height.
        assert_eq!(clamp_label_center(0.0, 0.0, 100.0, 7.0), 7.0);
        // Degenerate bar shorter than the label: falls back to the bar center
        // (a raw clamp would panic on lo > hi).
        assert_eq!(clamp_label_center(0.0, 40.0, 50.0, 7.0), 45.0);
    }

    #[test]
    fn nice_ticks_lie_within_range_and_are_evenly_spaced() {
        let (ticks, step) = nice_ticks(0.0, 256.0, 8);
        assert!(!ticks.is_empty());
        for &t in &ticks {
            assert!((-1e-6..=256.0 + 1e-6).contains(&t), "{t} out of range");
        }
        for w in ticks.windows(2) {
            assert!((w[1] - w[0] - step).abs() <= step * 1e-6, "uneven spacing");
        }
    }

    /// Expected values come from silx's `PlotAxisCore._ticksGenerator` with
    /// `scale="asinh"`, dpi 100 and the axis `inches` long. The last two cases
    /// take silx's linear-in-asinh fallback, whose labels are matplotlib's, so
    /// only their positions are compared.
    #[test]
    fn asinh_ticks_match_silx() {
        type Case = (f64, f64, f64, &'static [(f64, &'static str)]);
        let cases: &[Case] = &[
            (
                -1000.0,
                1000.0,
                4.0,
                &[
                    (-1000.0, "-1e3"),
                    (-10.0, "-1e1"),
                    (0.0, "0"),
                    (10.0, "1e1"),
                    (1000.0, "1e3"),
                ],
            ),
            (
                -5.0,
                2000.0,
                4.0,
                &[(0.0, "0"), (10.0, "1e1"), (100.0, "1e2"), (1000.0, "1e3")],
            ),
            (
                1.0,
                1e6,
                4.0,
                &[
                    (1.0, "1e0"),
                    (10.0, "1e1"),
                    (100.0, "1e2"),
                    (1000.0, "1e3"),
                    (10000.0, "1e4"),
                    (1e6, "1e6"),
                ],
            ),
            (
                -1e5,
                -1.0,
                4.0,
                &[
                    (-1e5, "-1e5"),
                    (-1e4, "-1e4"),
                    (-1000.0, "-1e3"),
                    (-100.0, "-1e2"),
                    (-10.0, "-1e1"),
                    (-1.0, "-1e0"),
                ],
            ),
            (
                -1e-3,
                1e-3,
                3.0,
                &[(-1e-3, "-1e-3"), (0.0, "0"), (1e-3, "1e-3")],
            ),
            (
                -100.0,
                100.0,
                8.0,
                &[
                    (-100.0, "-1e2"),
                    (-10.0, "-1e1"),
                    (-1.0, "-1e0"),
                    (0.0, "0"),
                    (1.0, "1e0"),
                    (10.0, "1e1"),
                    (100.0, "1e2"),
                ],
            ),
            (
                0.0,
                1e4,
                5.0,
                &[
                    (0.0, "0"),
                    (1.0, "1e0"),
                    (10.0, "1e1"),
                    (100.0, "1e2"),
                    (1000.0, "1e3"),
                ],
            ),
            (
                -1e4,
                0.0,
                5.0,
                &[
                    (-1000.0, "-1e3"),
                    (-100.0, "-1e2"),
                    (-10.0, "-1e1"),
                    (-1.0, "-1e0"),
                    (0.0, "0"),
                ],
            ),
            (
                0.001,
                0.002,
                3.0,
                &[
                    (0.001, ""),
                    (0.0012499998671878236, ""),
                    (0.0014999998125004568, ""),
                    (0.0017499998515628603, ""),
                    (0.002, ""),
                ],
            ),
            (
                -3.0,
                7.0,
                2.0,
                &[
                    (-3.0, ""),
                    (-0.33699716650642975, ""),
                    (1.4322731612405086, ""),
                    (7.0, ""),
                ],
            ),
        ];
        for &(lo, hi, inches, want) in cases {
            let mut axis = Axis::linear(lo, hi);
            axis.scale = Scale::Asinh;
            let got = asinh_ticks(&axis, inches).ticks;
            assert_eq!(got.len(), want.len(), "{lo}..{hi}: {got:?}");
            for ((gv, gl), (wv, wl)) in got.iter().zip(want) {
                assert!(
                    (gv - wv).abs() <= 1e-12 * wv.abs().max(1e-300),
                    "{lo}..{hi}: {gv} vs {wv}"
                );
                if !wl.is_empty() {
                    assert_eq!(gl, wl, "{lo}..{hi}");
                }
            }
        }
    }

    #[test]
    fn degenerate_or_inverted_range_yields_no_ticks() {
        assert!(nice_ticks(5.0, 5.0, 8).0.is_empty());
        assert!(nice_ticks(5.0, 1.0, 8).0.is_empty());
    }

    #[test]
    fn nice_ticks_divides_span_by_n_ticks_like_silx() {
        // silx niceNumbers divides by nTicks (not nTicks-1): [0, 100] with
        // nTicks=5 → niceNum(100/5=20, round) = 20 (the finding's example).
        let (_ticks, step) = nice_ticks(0.0, 100.0, 5);
        assert_eq!(step, 20.0);
    }

    /// silx's step 5 leaves only 5 in 0.1..9.9 and its step 1 only 1 in
    /// 0.45..1.55: each steps down once. Its step 2 already leaves 2 and 4 in
    /// 1.9..4.1, which stay.
    #[test]
    fn nice_ticks_steps_down_only_below_two_ticks() {
        let close = |got: (Vec<f64>, f64), want: &[f64], step: f64| {
            assert_eq!(got.0.len(), want.len(), "{got:?}");
            assert!(got.0.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9));
            assert!((got.1 - step).abs() < 1e-12, "{got:?}");
        };
        close(nice_ticks(0.1, 9.9, 3), &[2.0, 4.0, 6.0, 8.0], 2.0);
        close(nice_ticks(0.45, 1.55, 2), &[0.5, 1.0, 1.5], 0.5);
        close(nice_ticks(1.9, 4.1, 3), &[2.0, 4.0], 2.0);
    }

    #[test]
    fn log_decade_ticks_are_one_per_power_of_ten() {
        // [1, 1000] spans decades 0..=3 → 1, 10, 100, 1000.
        assert_eq!(
            log_decade_ticks(1.0, 1000.0),
            vec![1.0, 10.0, 100.0, 1000.0]
        );
        // Sub-decade range [2, 9] has no integer power of ten inside it.
        assert!(log_decade_ticks(2.0, 9.0).is_empty());
        // R2-39: a non-positive lower bound is clamped to 1.0 and still draws
        // (silx GLPlotFrame.py:371-375), instead of rendering tickless.
        assert_eq!(log_decade_ticks(0.0, 100.0), vec![1.0, 10.0, 100.0]);
        assert_eq!(log_decade_ticks(-1.0, 100.0), vec![1.0, 10.0, 100.0]);
        // Inverted limits still yield no ticks.
        assert!(log_decade_ticks(100.0, 1.0).is_empty());
    }

    #[test]
    fn log_decade_ticks_coarsen_wide_ranges() {
        // R2-39: 1e0..1e12 spans 12 decades > nTicks(5) → spacing = floor(12/5) =
        // 2, so ticks land every 2 decades (silx niceNumbersForLog10), 7 ticks
        // instead of 13.
        assert_eq!(
            log_decade_ticks(1.0, 1e12),
            vec![1.0, 100.0, 1e4, 1e6, 1e8, 1e10, 1e12]
        );
    }

    #[test]
    fn format_axis_log_tick_uses_silx_exponent_format() {
        // R2-39: silx GLPlotFrame.py:395 "1e%+03d" — signed exponent, ≥2 digits.
        assert_eq!(format_axis_log_tick(100.0), "1e+02");
        assert_eq!(format_axis_log_tick(1e9), "1e+09");
        assert_eq!(format_axis_log_tick(1e-6), "1e-06");
        assert_eq!(format_axis_log_tick(1e12), "1e+12");
    }

    #[test]
    fn linear_axis_has_no_minor_ticks() {
        // silx `_PlotAxis._ticksGenerator` emits sub-ticks only on log axes.
        let linear = Axis {
            min: 0.0,
            max: 10.0,
            scale: Scale::Linear,
            inverted: false,
        };
        assert!(minor_ticks(&linear).is_empty());
    }

    #[test]
    fn log_minor_ticks_gated_on_unit_spacing() {
        // R2-39: sub-ticks only when the decade spacing is 1 (silx step==1 gate).
        let narrow = Axis {
            min: 1.0,
            max: 100.0,
            scale: Scale::Log10,
            inverted: false,
        };
        // 2..9 for decade 1 and 2..9×10 for decade 10 (the top decade 100 is
        // dropped like silx's frange[:-1]); all within [1, 100].
        let minor = log_minor_ticks(&narrow);
        assert!(minor.contains(&2.0) && minor.contains(&90.0));
        assert!(!minor.contains(&200.0));
        // A wide, coarsened range (spacing > 1) draws no sub-ticks.
        let wide = Axis {
            min: 1.0,
            max: 1e12,
            scale: Scale::Log10,
            inverted: false,
        };
        assert!(log_minor_ticks(&wide).is_empty());
    }

    #[test]
    fn format_coord_scales_decimals_to_span() {
        // Wide span → few decimals; narrow span → more.
        assert_eq!(format_coord(123.456, 0.0, 1000.0), "123");
        assert_eq!(format_coord(1.2345, 0.0, 10.0), "1.2");
        assert_eq!(format_coord(0.012345, 0.0, 0.1), "0.012");
        // Degenerate span falls back to 3 decimals.
        assert_eq!(format_coord(1.5, 5.0, 5.0), "1.500");
    }

    #[test]
    fn crosshair_label_numeric_uses_span_scaled_decimals() {
        // Numeric X axis: both halves go through format_coord; the time offset and
        // zone are inert.
        let label = crosshair_label(
            1.2345,
            0.012345,
            (0.0, 10.0),
            (0.0, 0.1),
            TickMode::Numeric,
            1_600_000_000.0, // ignored under Numeric
            TimeZone::Utc,
        );
        assert_eq!(label, "1.2, 0.012");
    }

    #[test]
    fn crosshair_label_time_series_reads_wall_clock_of_x_plus_offset() {
        // TimeSeries X axis: the readout shows the absolute wall-clock time of the
        // relative cursor X plus the epoch offset (the f32-safe strip-chart path),
        // so it matches the X tick labels. Y stays numeric.
        let offset = DateTime::from_civil(2021, 1, 4, 9, 30, 0, 0).to_epoch_seconds();
        // 125.5 s into the window -> 09:32:05.500.
        let label = crosshair_label(
            125.5,
            42.0,
            (0.0, 300.0),
            (0.0, 100.0),
            TickMode::TimeSeries,
            offset,
            TimeZone::Utc,
        );
        assert_eq!(label, "2021-01-04 09:32:05.500, 42");
    }

    #[test]
    fn crosshair_label_time_series_applies_time_zone() {
        // A +9h fixed-offset zone (KST) shifts the displayed wall clock east by 9h.
        let offset = DateTime::from_civil(2021, 1, 4, 0, 0, 0, 0).to_epoch_seconds();
        let label = crosshair_label(
            0.0,
            1.0,
            (0.0, 60.0),
            (0.0, 100.0),
            TickMode::TimeSeries,
            offset,
            TimeZone::FixedOffset {
                seconds_east: 32400,
            },
        );
        assert_eq!(label, "2021-01-04 09:00:00.000, 1");
    }

    #[test]
    fn axis_ticks_time_series_yields_datetime_labels() {
        // A one-week window in epoch seconds (2021-01-04 .. 2021-01-11 UTC).
        let min = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 0, 0, 0, 0)
            .to_epoch_seconds();
        let max = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 11, 0, 0, 0, 0)
            .to_epoch_seconds();
        let axis = Axis {
            min,
            max,
            scale: Scale::Linear,
            inverted: false,
        };
        let ticks =
            axis_ticks_with_mode(&axis, 8, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        assert!(!ticks.is_empty(), "time-series ticks empty");
        // The week window selects the Days unit -> ISO date labels "YYYY-MM-DD".
        for (_, label) in &ticks {
            assert_eq!(label.len(), 10, "label {label:?} not an ISO date");
            let parts: Vec<&str> = label.split('-').collect();
            assert_eq!(parts.len(), 3, "label {label:?} not Y-M-D");
            assert_eq!(parts[0], "2021", "year wrong in {label:?}");
        }
        // Every tick lies within [min, max]: the bracket ticks calc_ticks emits
        // one beyond each end are culled (R2-37, silx visibleDatetimes filter).
        // This window is day-aligned so the endpoints coincide with min/max.
        for (pos, _) in &ticks {
            assert!(
                *pos >= min - 1e-6 && *pos <= max + 1e-6,
                "tick {pos} outside [{min}, {max}]"
            );
        }
        assert!((ticks.first().unwrap().0 - min).abs() <= 1e-6);
        assert!((ticks.last().unwrap().0 - max).abs() <= 1e-6);
    }

    #[test]
    fn axis_ticks_time_series_culls_bracket_ticks_outside_range() {
        // A window whose ends fall BETWEEN day boundaries: 2021-01-04 12:00 ..
        // 2021-01-10 12:00 UTC. calc_ticks brackets one day-tick beyond each end
        // (01-04 and 01-11), which R2-37 must cull so no tick paints in the gutter.
        let min = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 12, 0, 0, 0)
            .to_epoch_seconds();
        let max = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 10, 12, 0, 0, 0)
            .to_epoch_seconds();
        let axis = Axis {
            min,
            max,
            scale: Scale::Linear,
            inverted: false,
        };
        let ticks =
            axis_ticks_with_mode(&axis, 8, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        assert!(!ticks.is_empty(), "time-series ticks empty");
        for (pos, label) in &ticks {
            assert!(
                *pos >= min && *pos <= max,
                "bracket tick {label:?} at {pos} not culled to [{min}, {max}]"
            );
        }
        // The first in-range day boundary is 01-05, the last is 01-10 (01-04 and
        // 01-11 are the culled brackets).
        let first_day = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 5, 0, 0, 0, 0)
            .to_epoch_seconds();
        assert!((ticks.first().unwrap().0 - first_day).abs() <= 1e-6);
    }

    #[test]
    fn axis_ticks_time_series_offset_shifts_positions_keeps_absolute_labels() {
        // A caller storing relative X (epoch - offset) must get the SAME wall-clock
        // labels as the absolute-epoch layout, with every tick position shifted
        // back by the offset so it lands at the right pixel. This is the f32-safe
        // strip-chart path: small relative vertices, absolute wall-clock ticks.
        let offset = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 0, 0, 0, 0)
            .to_epoch_seconds();
        let span = 6.0 * 86400.0; // a one-week window
        // Absolute layout: the X values ARE epoch, offset 0.
        let abs_axis = Axis {
            min: offset,
            max: offset + span,
            scale: Scale::Linear,
            inverted: false,
        };
        let abs =
            axis_ticks_with_mode(&abs_axis, 8, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        // Relative layout: the X values are epoch - offset (start at 0); the offset
        // is supplied so the labels still read absolute.
        let rel_axis = Axis {
            min: 0.0,
            max: span,
            scale: Scale::Linear,
            inverted: false,
        };
        let rel = axis_ticks_with_mode(
            &rel_axis,
            8,
            4.0,
            TickMode::TimeSeries,
            TimeZone::Utc,
            offset,
        )
        .ticks;
        assert_eq!(abs.len(), rel.len());
        assert!(!rel.is_empty());
        for ((abs_pos, abs_label), (rel_pos, rel_label)) in abs.iter().zip(&rel) {
            assert_eq!(
                abs_label, rel_label,
                "labels must match the absolute layout"
            );
            assert!(
                (abs_pos - rel_pos - offset).abs() < 1e-6,
                "position {abs_pos} should be {rel_pos} + {offset}"
            );
        }
        // The relative positions stay small (f32-safe), not ~1.6e9.
        assert!(rel.last().unwrap().0 <= span + 1.0);
    }

    #[test]
    fn axis_ticks_time_series_honors_max_ticks_count() {
        // R3-5: the TimeSeries arm must scale with the adaptive `max_ticks`
        // (like the numeric arm), not a fixed count. A 20-hour window with a
        // larger tick budget yields more ticks — before the fix both budgets
        // used the hardcoded 5 and produced identical output.
        let min = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 0, 0, 0, 0)
            .to_epoch_seconds();
        let max = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 20, 0, 0, 0)
            .to_epoch_seconds();
        let axis = Axis {
            min,
            max,
            scale: Scale::Linear,
            inverted: false,
        };
        let few =
            axis_ticks_with_mode(&axis, 5, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        let many =
            axis_ticks_with_mode(&axis, 15, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        assert!(
            many.len() > few.len(),
            "TimeSeries must honor max_ticks: 15 -> {} ticks vs 5 -> {} ticks",
            many.len(),
            few.len()
        );
    }

    #[test]
    fn axis_ticks_numeric_mode_matches_default_path() {
        // The Numeric tick mode must produce exactly the pre-existing numeric
        // ticks (zero behavior change).
        let axis = Axis {
            min: 0.0,
            max: 256.0,
            scale: Scale::Linear,
            inverted: false,
        };
        let numeric =
            axis_ticks_with_mode(&axis, 8, 4.0, TickMode::Numeric, TimeZone::Utc, 0.0).ticks;
        let default_path = axis_ticks(&axis, 8, 4.0).ticks;
        assert_eq!(numeric, default_path);
        // And the labels are plain numbers, not dates (no '-' separators after a
        // possible leading sign).
        for (_, label) in &numeric {
            assert!(
                !label.trim_start_matches('-').contains('-'),
                "numeric label {label:?} looks like a date"
            );
        }
    }

    #[test]
    fn axis_ticks_time_series_log_axis_falls_back_to_numeric_decades() {
        // A TimeSeries request on a log axis is ignored (silx ties the time
        // locator to the linear/numeric axis): decade ticks are produced.
        let axis = Axis {
            min: 1.0,
            max: 1000.0,
            scale: Scale::Log10,
            inverted: false,
        };
        let ts =
            axis_ticks_with_mode(&axis, 8, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        let log = axis_ticks_with_mode(&axis, 8, 4.0, TickMode::Numeric, TimeZone::Utc, 0.0).ticks;
        assert_eq!(ts, log, "log axis should ignore TimeSeries");
    }

    #[test]
    fn axis_ticks_time_series_honors_time_zone() {
        // Same epoch window, laid out in UTC+09:00: daily ticks land on zone
        // midnight and the labels read as the zone-local dates, differing from
        // the UTC layout.
        let jst = TimeZone::FixedOffset {
            seconds_east: 32400,
        };
        let min = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 4, 0, 0, 0, 0)
            .to_epoch_seconds_tz(jst);
        let max = crate::core::dtime_ticks::DateTime::from_civil(2021, 1, 11, 0, 0, 0, 0)
            .to_epoch_seconds_tz(jst);
        let axis = Axis {
            min,
            max,
            scale: Scale::Linear,
            inverted: false,
        };
        let jst_ticks = axis_ticks_with_mode(&axis, 8, 4.0, TickMode::TimeSeries, jst, 0.0).ticks;
        let utc_ticks =
            axis_ticks_with_mode(&axis, 8, 4.0, TickMode::TimeSeries, TimeZone::Utc, 0.0).ticks;
        assert!(!jst_ticks.is_empty(), "zoned ticks empty");
        // Every tick sits at local midnight in the zone, and the first label is
        // the zone-local ISO date.
        for (pos, _) in &jst_ticks {
            let d = crate::core::dtime_ticks::DateTime::from_epoch_seconds_tz(*pos, jst);
            assert_eq!((d.hour, d.minute, d.second), (0, 0, 0));
        }
        assert_eq!(jst_ticks.first().unwrap().1, "2021-01-04");
        // The zone offset actually moved the positions vs the UTC layout.
        let jst_pos: Vec<f64> = jst_ticks.iter().map(|(p, _)| *p).collect();
        let utc_pos: Vec<f64> = utc_ticks.iter().map(|(p, _)| *p).collect();
        assert_ne!(jst_pos, utc_pos);
    }

    #[test]
    fn draw_lines_clips_vertical_and_horizontal_to_viewport() {
        // Reproduce the data-space bounds draw_lines builds from a transform and
        // assert the infinite lines clip to the viewport edges. The transform
        // maps data [0,10]x[0,10] over a 100x100 area.
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let t = Transform::new(0.0, 10.0, 0.0, 10.0, area);
        let bounds = Rect::from_min_max(
            pos2(t.x.min as f32, t.y.min as f32),
            pos2(t.x.max as f32, t.y.max as f32),
        );

        // Vertical infinite line x = 4 (slope inf, intercept 4).
        let vline = Line::new(f64::INFINITY, 4.0);
        let (a, b) = vline
            .clipped_segment(bounds)
            .expect("vline crosses viewport");
        // Endpoints land on the top/bottom data-y edges at x = 4.
        assert_eq!(a.x, 4.0);
        assert_eq!(b.x, 4.0);
        assert_eq!(a.y.min(b.y), 0.0); // y_min edge
        assert_eq!(a.y.max(b.y), 10.0); // y_max edge

        // Horizontal infinite line y = 7 (slope 0, intercept 7).
        let hline = Line::new(0.0, 7.0);
        let (a, b) = hline
            .clipped_segment(bounds)
            .expect("hline crosses viewport");
        // Endpoints land on the left/right data-x edges at y = 7.
        assert_eq!(a.x.min(b.x), 0.0); // x_min edge
        assert_eq!(a.x.max(b.x), 10.0); // x_max edge
        assert_eq!(a.y, 7.0);
        assert_eq!(b.y, 7.0);

        // A line outside the viewport yields no segment (skipped by draw_lines).
        let outside = Line::new(f64::INFINITY, 99.0);
        assert!(outside.clipped_segment(bounds).is_none());
    }

    #[test]
    fn layout_axes_hidden_zeroes_all_gutters() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        // Axes shown (default): non-zero gutters reserve space inside the rect.
        let shown = layout(full, &ChromeRequest::default());
        assert!(shown.data_area.left() > full.left());
        assert!(shown.data_area.bottom() < full.bottom());
        // Axes hidden: every axis gutter collapses to zero; the data area is the
        // whole rect (silx setAxesDisplayed(False) -> setAxesMargins(0,0,0,0)).
        let hidden = layout(
            full,
            &ChromeRequest {
                axes_hidden: true,
                ..Default::default()
            },
        );
        assert_eq!(hidden.data_area, full);
        assert!(hidden.colorbar.is_none());
    }

    #[test]
    fn layout_axes_hidden_still_reserves_colorbar_strip() {
        // Hiding the axes zeroes the axis gutters but the colorbar (a separate
        // silx widget) still claims its right strip.
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let hidden_cbar = layout(
            full,
            &ChromeRequest {
                axes_hidden: true,
                colorbar: true,
                ..Default::default()
            },
        );
        let bar = hidden_cbar.colorbar.expect("colorbar rect");
        // Top/bottom/left gutters are zero; only the right is reduced for the bar.
        assert_eq!(hidden_cbar.data_area.left(), full.left());
        assert_eq!(hidden_cbar.data_area.top(), full.top());
        assert_eq!(hidden_cbar.data_area.bottom(), full.bottom());
        assert!(hidden_cbar.data_area.right() < full.right());
        assert!(bar.left() >= hidden_cbar.data_area.right());
    }

    #[test]
    fn layout_reserves_right_gutter_only_with_colorbar() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let no_bar = layout(full, &ChromeRequest::default());
        assert!(no_bar.colorbar.is_none());
        let with_bar = layout(
            full,
            &ChromeRequest {
                colorbar: true,
                ..Default::default()
            },
        );
        let bar = with_bar.colorbar.expect("colorbar rect");
        // The colorbar sits to the right of the (narrower) data area.
        assert!(bar.left() >= with_bar.data_area.right());
        assert!(with_bar.data_area.right() < no_bar.data_area.right());
    }

    #[test]
    fn layout_histogram_colorbar_is_pinned_to_the_data_area() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(600.0, 300.0));
        let plain = layout(full, &ChromeRequest::default());
        let with_bar = layout(
            full,
            &ChromeRequest {
                colorbar: true,
                ..Default::default()
            },
        );
        let i = with_bar.colorbar.expect("colorbar rect");
        assert!((i.width() - CBAR_INTERACTIVE_WIDTH).abs() < 1e-3);
        assert!(with_bar.data_area.right() < plain.data_area.right());
        assert_eq!(i.top(), with_bar.data_area.top());
        assert_eq!(i.bottom(), with_bar.data_area.bottom());
    }

    #[test]
    fn layout_y2_axis_is_drawn_inside_the_margins() {
        // silx draws the y2 axis in the same right margin: the data area is the
        // same with or without it, and no colorbar rect appears.
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let plain = layout(full, &ChromeRequest::default());
        let with_y2 = layout(
            full,
            &ChromeRequest {
                y2: true,
                ..Default::default()
            },
        );
        assert!(with_y2.colorbar.is_none());
        assert_eq!(with_y2.data_area, plain.data_area);
    }

    #[test]
    fn layout_stacks_extra_axes_outward_per_side() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let plain = layout(full, &ChromeRequest::default());
        let req = ChromeRequest {
            extra: vec![
                ExtraAxisChrome {
                    side: AxisSide::Right,
                    label: false,
                },
                ExtraAxisChrome {
                    side: AxisSide::Right,
                    label: false,
                },
                ExtraAxisChrome {
                    side: AxisSide::Left,
                    label: false,
                },
            ],
            ..Default::default()
        };
        let l = layout(full, &req);
        // Extra axes are drawn inside the margins: the data area is unchanged.
        assert_eq!(l.data_area, plain.data_area);
        assert_eq!(l.extra.len(), 3);
        // Two right axes stack outward (second baseline is further right), and the
        // left axis sits left of the data area.
        assert_eq!(l.extra[0].side, AxisSide::Right);
        assert_eq!(l.extra[1].side, AxisSide::Right);
        assert!(l.extra[1].baseline_x > l.extra[0].baseline_x);
        assert!(l.extra[0].baseline_x >= l.data_area.right());
        assert_eq!(l.extra[2].side, AxisSide::Left);
        assert!(l.extra[2].baseline_x <= l.data_area.left());
    }

    #[test]
    fn layout_clearing_returns_the_text_of_the_area_it_returns() {
        // Under the aspect lock the y range, and so the y labels, follow the
        // area's width: they can widen or narrow as the left gutter grows.
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(615.0, 470.0));
        let req = ChromeRequest::default();
        let silx = layout(full, &req).data_area;
        for narrower in [100.0, 60.0] {
            let measure = |area: Rect| AxisText {
                bottom: AxisReach {
                    ticks: 20.0,
                    title: 15.0,
                    ..Default::default()
                },
                left: AxisReach {
                    ticks: if area.width() < silx.width() - 2.0 {
                        narrower
                    } else {
                        80.0
                    },
                    title: 15.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let (l, text) = layout_clearing(full, &req, measure);
            assert_eq!(text, measure(l.data_area), "{narrower}");
            assert!(text.fits(l.plot, l.data_area, &req), "{narrower}");
        }
    }

    /// Each extra axis' spine sits [`STACK_GAP`] past the text of the axis
    /// before it on its side, its labels or offset text and then its title:
    /// the y axis on the left, the y2 axis on the right or the frame without
    /// one. The gutters grow to hold the stacks.
    #[test]
    fn layout_clearing_stacks_extra_axes_past_the_text_before_them() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 500.0));
        let reach = |ticks, title, offset| AxisReach {
            ticks,
            title,
            offset,
        };
        for y2 in [true, false] {
            let req = ChromeRequest {
                y2,
                extra: [
                    AxisSide::Left,
                    AxisSide::Right,
                    AxisSide::Left,
                    AxisSide::Right,
                ]
                .map(|side| ExtraAxisChrome { side, label: true })
                .to_vec(),
                ..Default::default()
            };
            let text = AxisText {
                bottom: reach(20.0, 15.0, 0.0),
                // The offset text reaches past the labels: the title past it.
                left: reach(40.0, 15.0, 70.0),
                right: if y2 {
                    reach(30.0, 0.0, 10.0)
                } else {
                    AxisReach::default()
                },
                extra: vec![
                    reach(50.0, 15.0, 30.0),
                    reach(35.0, 15.0, 80.0),
                    reach(30.0, 0.0, 0.0),
                    reach(60.0, 15.0, 0.0),
                ],
            };
            let (l, laid) = layout_clearing(full, &req, |_| text.clone());
            let (area, slots) = (l.data_area, &l.extra);
            assert!(laid.fits(l.plot, area, &req), "y2 {y2}");
            assert_eq!(area.left() - slots[0].baseline_x, 89.0 + STACK_GAP);
            assert_eq!(
                area.left() - slots[2].baseline_x,
                89.0 + STACK_GAP + 69.0 + STACK_GAP
            );
            let first_right = if y2 { 30.0 + STACK_GAP } else { 0.0 };
            assert_eq!(slots[1].baseline_x - area.right(), first_right, "y2 {y2}");
            assert_eq!(
                slots[3].baseline_x - area.right(),
                first_right + 99.0 + STACK_GAP,
                "y2 {y2}"
            );
            assert_eq!(
                slots[0].baseline_x - slots[0].label_x,
                50.0 + TITLE_GAP + 7.5
            );
            assert_eq!(
                slots[1].label_x - slots[1].baseline_x,
                80.0 + TITLE_GAP + 7.5
            );
            assert!(slots[2].baseline_x - 30.0 >= l.plot.left(), "y2 {y2}");
            assert!(
                slots[3].baseline_x + 60.0 + TITLE_GAP + 15.0 <= l.plot.right(),
                "y2 {y2}"
            );
        }
    }

    #[test]
    fn layout_hidden_axes_drop_extra_slots() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let l = layout(
            full,
            &ChromeRequest {
                axes_hidden: true,
                extra: vec![ExtraAxisChrome {
                    side: AxisSide::Right,
                    label: true,
                }],
                ..Default::default()
            },
        );
        // Hidden axes zero the gutters and draw no extra-axis chrome.
        assert!(l.extra.is_empty());
        assert_eq!(l.data_area, full);
    }

    #[test]
    fn layout_margins_are_int_truncated_ratios_of_the_plot_rect() {
        // silx `GLPlotFrame.margins`: int(ratio * size) per side.
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(615.0, 470.0));
        let l = layout(full, &ChromeRequest::default());
        assert_eq!(l.plot, full);
        assert_eq!(
            l.data_area,
            Rect::from_min_max(pos2(92.0, 47.0), pos2(554.0, 400.0))
        );
        let custom = layout(
            full,
            &ChromeRequest {
                margins: Margins {
                    left: 0.2,
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.5,
                },
                ..Default::default()
            },
        );
        assert_eq!(
            custom.data_area,
            Rect::from_min_max(pos2(123.0, 0.0), pos2(615.0, 235.0))
        );
    }

    /// silx's `Rows` title at 101.6 dpi (`Text2D` log: anchor (21.5, 220.5),
    /// `ROTATE_270`, centre / bottom, image 15 x 37): the quad spans screen
    /// x 6..21 and y 202..239, so the baseline is at x = 6 + 13 and the first
    /// ink column (image column 1) starts at y = 238.
    #[test]
    fn the_rotated_label_is_silxs_rotated_quad() {
        let ctx = egui::Context::default();
        crate::core::items::set_dots_per_inch(&ctx, 101.6);
        let mut quad = None;
        for _ in 0..3 {
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = plot_font::text_font(ui.ctx());
                draw_rotated_label(
                    ui.painter(),
                    pos2(21.5, 220.5),
                    VAlign::Bottom,
                    "Rows",
                    font,
                    Color32::WHITE,
                    400.0,
                );
            });
            quad = out.shapes.into_iter().find_map(|s| match s.shape {
                egui::epaint::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                    Some(m)
                }
                _ => None,
            });
        }
        let texts = painted_texts(&ctx);
        let quad = quad.expect("a text quad");
        let xs = quad.vertices.iter().map(|v| v.pos.x);
        let ys = quad.vertices.iter().map(|v| v.pos.y);
        assert_eq!(xs.clone().fold(f32::MAX, f32::min), 6.0);
        assert_eq!(xs.fold(f32::MIN, f32::max), 21.0);
        assert_eq!(ys.clone().fold(f32::MAX, f32::min), 202.0);
        assert_eq!(ys.fold(f32::MIN, f32::max), 239.0);
        let t = &texts[0];
        let g = t.galley.rows[0]
            .row
            .glyphs
            .iter()
            .find(|g| !g.uv_rect.is_nothing())
            .expect("ink");
        assert_eq!(t.pos.x + g.pos.y, 6.0 + 13.0, "baseline column");
        let ink_start = t.pos.y - (g.pos.x + g.uv_rect.offset.x);
        assert_eq!(ink_start, 238.0, "first ink column");
    }
}
