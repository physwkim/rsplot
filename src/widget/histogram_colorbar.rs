//! Interactive histogram colorbar (pyqtgraph `HistogramLUTItem`-style).
//!
//! [`HistogramColorBar`] pairs a vertical colormap gradient with the active
//! image's value-distribution histogram and two draggable handles marking the
//! colormap's `vmin`/`vmax` levels. Dragging a handle — or picking "Auto range"
//! from the right-click context menu (pyqtgraph `autoLevel`: the data extremes)
//! — returns the new levels via
//! [`HistogramColorBarResponse::dragged_levels`]; the owner (e.g. `ImageView`)
//! applies them to the colormap — the same single-owner drag pattern as
//! [`crate::widget::radar_view::RadarView`].
//!
//! This is an intentional pyqtgraph-style addition, not a silx widget: silx
//! adjusts levels through a separate `ColormapDialog`. The bar's value axis spans
//! the **data range and both levels** (padded for drag headroom) and holds while a
//! level handle is dragged — unlike the static
//! [`crate::widget::colorbar::ColorBarWidget`]
//! whose axis is exactly `[vmin, vmax]`. The two never share an axis meaning, so
//! they stay distinct widgets.
//!
//! All value↔pixel mapping, hit-testing, and level clamping is factored into
//! pure free functions that are unit-tested without a GPU/device; the `ui`
//! rendering itself needs an [`egui::Painter`] only (no wgpu).

use egui::{Color32, FontId, Rect, Sense, Shape, Stroke, Vec2, pos2};

use crate::core::colormap::{Colormap, Normalization};
use crate::widget::colorbar::format_end_label;

/// Which level handle a hit-test / drag refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// The low level (`vmin`), drawn at the bottom.
    Min,
    /// The high level (`vmax`), drawn at the top.
    Max,
}

/// Margin added on each end of the axis, as a fraction of the (transformed)
/// span: silx `setDataMargins(0.125, 0.125, ..)` (ColormapDialog.py:518). It is
/// also how far one drag reaches past the outermost value.
const AXIS_PAD_FRAC: f64 = 0.125;
/// Gradient-strip thickness in points (matches silx `_ColorScale`, 25 px).
const BAR_THICKNESS: f32 = 25.0;
/// Minimum cross-axis room reserved on the right for value labels, in points.
/// The actual reserve is measured from the formatted labels each frame (so they
/// never clip); this is only the floor when the labels are empty/tiny.
const MIN_LABEL_WIDTH: f32 = 32.0;
/// Gap between widget sub-areas / label gap, in points.
const GAP: f32 = 4.0;
/// Half-size of the triangle handle marker, in points.
const HANDLE_TRI: f32 = 5.0;
/// Half-height of a handle's draggable grab band, in points.
const HANDLE_GRAB_HALF: f32 = 5.0;
/// Tick/label font size, in points.
const FONT_SIZE: f32 = 11.0;
/// Vertical inset so edge handles/labels are not clipped at the rect edges.
const V_INSET: f32 = 6.0;

// ── Pure mapping / hit-test / clamp helpers ─────────────────────────────────

/// The scale of the bar's value axis under `norm`: silx's histogram plot is
/// logarithmic under log normalization and linear otherwise
/// (`_updateDisplayMode`, ColormapDialog.py:800-809).
fn axis_scale(norm: Normalization) -> Normalization {
    match norm {
        Normalization::Log => Normalization::Log,
        _ => Normalization::Linear,
    }
}

/// The bar's value axis `(lo, hi)` for a `data_range` under `norm`: the data
/// range, sanitized (swapped if reversed; under log a lower end `<= 0` gives way
/// to the upper one, the only positive value the range holds; widened by a tenth
/// of the value when empty) and padded by an eighth of its span on the
/// axis (in decades under log) at each end.
pub fn axis_range(data_range: (f64, f64), norm: Normalization) -> (f64, f64) {
    let (mut lo, mut hi) = data_range;
    if hi < lo {
        std::mem::swap(&mut lo, &mut hi);
    }
    // Log requires strictly-positive bounds before transforming.
    if norm == Normalization::Log {
        if hi <= 0.0 || !hi.is_finite() {
            // silx's limits for a plot with nothing to show.
            (lo, hi) = (1.0, 100.0);
        } else if lo <= 0.0 || !lo.is_finite() {
            lo = hi;
        }
    }
    // silx `checkAxisLimits` (panzoom.py:48-72), ahead of the margins.
    if lo == hi {
        let half = if lo == 0.0 { 0.1 } else { 0.1 * lo.abs() };
        (lo, hi) = (lo - half, hi + half);
    }
    let scale = axis_scale(norm);
    let tl = scale.transform(lo);
    let th = scale.transform(hi);
    if !tl.is_finite() || !th.is_finite() {
        return (lo, if hi > lo { hi } else { lo + 1.0 });
    }
    let pad = (th - tl) * AXIS_PAD_FRAC;
    (
        scale.inverse_transform(tl - pad),
        scale.inverse_transform(th + pad),
    )
}

/// The span [`axis_range`] pads: the data and both levels, as silx's dialog
/// bounds its histogram plot by both (`_updateLutItem`,
/// ColormapDialog.py:703-742). A log axis has no place for a level `<= 0`
/// (`_getDisplayableRange`, :488-512), and data reaching there starts at its
/// smallest `positive` value.
fn axis_span(
    data_range: (f64, f64),
    positive: Option<f64>,
    levels: [f64; 2],
    norm: Normalization,
) -> (f64, f64) {
    let (a, b) = data_range;
    let (mut lo, mut hi) = (a.min(b), a.max(b));
    if norm == Normalization::Log && lo <= 0.0 && hi > 0.0 {
        lo = positive.map_or(hi, |p| p.min(hi));
    }
    let shown = |v: &f64| v.is_finite() && (norm != Normalization::Log || *v > 0.0);
    for v in levels.into_iter().filter(shown) {
        (lo, hi) = (lo.min(v), hi.max(v));
    }
    (lo, hi)
}

/// Map a data value to its `[0, 1]` fraction along the axis `[lo, hi]` (0 at
/// `lo`/bottom, 1 at `hi`/top; logarithmic under [`Normalization::Log`], linear
/// otherwise), clamped. Returns 0 for a degenerate
/// axis. Non-finite transforms (e.g. log of a non-positive value) clamp to the
/// near end.
pub fn value_to_frac(v: f64, lo: f64, hi: f64, norm: Normalization) -> f64 {
    let scale = axis_scale(norm);
    let tl = scale.transform(lo);
    let th = scale.transform(hi);
    if !tl.is_finite() || !th.is_finite() || th <= tl {
        return 0.0;
    }
    let tv = scale.transform(v);
    ((tv - tl) / (th - tl)).clamp(0.0, 1.0)
}

/// Inverse of [`value_to_frac`]: map a `[0, 1]` fraction back to a data value on
/// the axis `[lo, hi]` under `norm`. Returns `lo` for a degenerate axis.
pub fn frac_to_value(frac: f64, lo: f64, hi: f64, norm: Normalization) -> f64 {
    let scale = axis_scale(norm);
    let tl = scale.transform(lo);
    let th = scale.transform(hi);
    if !tl.is_finite() || !th.is_finite() || th <= tl {
        return lo;
    }
    let t = tl + frac.clamp(0.0, 1.0) * (th - tl);
    scale.inverse_transform(t)
}

/// Index of the first histogram bin drawn under `norm`, `None` when no bin is:
/// silx `_ColormapHistogram._computeNormalizedHistogram` keeps the bins whose
/// lower edge `norm` accepts (`is_valid`: `> 0` for log, `>= 0` for sqrt).
pub fn first_valid_bin(edges: &[f64], norm: Normalization) -> Option<usize> {
    let valid = |e: f64| match norm {
        Normalization::Log => e > 0.0,
        Normalization::Sqrt => e >= 0.0,
        _ => true,
    };
    // Lower edges only; edges increase monotonically.
    edges
        .split_last()
        .and_then(|(_, lower)| lower.iter().position(|&e| valid(e)))
}

/// Which handle (if any) a pointer at `pointer_frac` grabs, given the handle
/// fractions and a tolerance `tol` (all in `[0, 1]` axis fraction). When both
/// are within tolerance the max handle wins (silx picks the top-most marker).
pub fn hit_handle(pointer_frac: f64, vmin_frac: f64, vmax_frac: f64, tol: f64) -> Option<Handle> {
    // silx `_getMarkerAt` picks the top-most marker; "Max" is added after
    // "Min", so it wins whenever both are in reach (including vmin == vmax).
    if (pointer_frac - vmax_frac).abs() <= tol {
        Some(Handle::Max)
    } else if (pointer_frac - vmin_frac).abs() <= tol {
        Some(Handle::Min)
    } else {
        None
    }
}

/// The level pair the context menu's "Auto range" resets to off a log axis (pyqtgraph
/// `HistogramLUTItem.imageChanged(autoLevel=True)`: the data extremes): the
/// data range, swapped if reversed; `None` when degenerate or non-finite
/// (there is no sensible pair to set).
pub fn auto_range_levels(data_range: (f64, f64)) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = data_range;
    if hi < lo {
        std::mem::swap(&mut lo, &mut hi);
    }
    (lo.is_finite() && hi.is_finite() && hi > lo).then_some((lo, hi))
}

/// "Auto range" under `norm`. Under log it never picks a level `<= 0`: silx
/// `LogarithmicNormalization.autoscale_minmax` (math/colormap.py:421-422) takes
/// the smallest `positive` value, and without one the minimum is
/// `DEFAULT_RANGE`'s and the maximum no lower (math/colormap.py:290-297).
fn auto_levels(
    data_range: (f64, f64),
    positive: Option<f64>,
    norm: Normalization,
) -> Option<(f64, f64)> {
    if norm != Normalization::Log {
        return auto_range_levels(data_range);
    }
    let lo = data_range.0.min(data_range.1);
    let hi = data_range.0.max(data_range.1);
    if lo > 0.0 {
        return auto_range_levels((lo, hi));
    }
    match positive {
        Some(positive) => auto_range_levels((positive.min(hi), hi)),
        None => {
            let (min, max) = (1.0, 10.0);
            let hi = if hi.is_finite() { hi } else { max };
            Some((min, hi.max(min)))
        }
    }
}

/// Apply a dragged `handle` to `value` and return the new `(vmin, vmax)` pair
/// (silx `ColormapDialog._plotMinMarkerConstraint` / `_plotMaxMarkerConstraint`):
/// the min handle may reach `vmax` and the max handle `vmin`, with no minimum
/// separation. `[lo, hi]` is the visible axis, which bounds the pointer, but
/// the level order wins over it; the non-dragged level is preserved.
pub fn apply_handle_drag(
    handle: Handle,
    value: f64,
    vmin: f64,
    vmax: f64,
    lo: f64,
    hi: f64,
) -> (f64, f64) {
    match handle {
        Handle::Min => (value.clamp(lo, hi).min(vmax), vmax),
        Handle::Max => (vmin, value.clamp(lo, hi).max(vmin)),
    }
}

/// Where silx's blue "Gamma" marker sits (`ColormapDialog._updateGammaPosition`):
/// the value whose normalized ratio is one half, `vmin + range * 0.5^(1/gamma)`;
/// `vmin` when the range is not positive.
pub fn gamma_marker_value(vmin: f64, vmax: f64, gamma: f64) -> f64 {
    let range = vmax - vmin;
    if range > 0.0 {
        vmin + range * 0.5_f64.powf(1.0 / gamma)
    } else {
        vmin
    }
}

/// The gamma a dragged marker at `pos` stands for (silx
/// `_histogramRangeMoving`), clipped to the gamma spin box's `[0.01, 100]`.
pub fn gamma_from_marker(pos: f64, vmin: f64, vmax: f64) -> f64 {
    const GAMMA_MIN: f64 = 0.01;
    const GAMMA_MAX: f64 = 100.0;
    if vmax < vmin {
        1.0
    } else if pos >= vmax {
        GAMMA_MAX
    } else if pos <= vmin {
        GAMMA_MIN
    } else {
        (0.5_f64.ln() / ((pos - vmin) / (vmax - vmin)).ln()).clamp(GAMMA_MIN, GAMMA_MAX)
    }
}

// ── Widget ──────────────────────────────────────────────────────────────────

/// An interactive histogram colorbar. Built fresh each frame by its owner from
/// the active colormap, the image's value range, the value-distribution
/// histogram, and the current `vmin`/`vmax`.
#[derive(Clone, Debug)]
pub struct HistogramColorBar {
    /// The colormap whose gradient and LUT are shown.
    pub colormap: Colormap,
    /// The image's value range `(min, max)`; the axis is derived from this via
    /// [`axis_range`].
    pub data_range: (f64, f64),
    /// `(counts, edges)` from [`crate::core::histogram::compute_histogram`], or
    /// `None` to draw the gradient + handles without a histogram.
    pub histogram: Option<(Vec<u64>, Vec<f64>)>,
    /// Current low level (drawn as the bottom handle).
    pub vmin: f64,
    /// Current high level (drawn as the top handle).
    pub vmax: f64,
    /// Absolute screen `(top, bottom)` the gradient strip + histogram + handles
    /// should span, so the bar aligns with an external reference (the owning
    /// image's data-area guides). `None` falls back to the allocated box inset by
    /// `V_INSET`. Set by the owner from the image plot's data-area rect.
    pub bar_bounds: Option<(f32, f32)>,
}

/// The result of [`HistogramColorBar::ui`]: the allocated [`egui::Response`] plus
/// the new `(vmin, vmax)` levels when a handle was dragged (or the context
/// menu's "Auto range" was chosen) this frame.
pub struct HistogramColorBarResponse {
    /// The egui response of the allocated widget area.
    pub response: egui::Response,
    /// The new `(vmin, vmax)` when the levels changed this frame — a handle
    /// drag, or "Auto range" from the right-click menu (the data extremes) —
    /// ready to apply to the colormap; `None` when nothing changed.
    pub dragged_levels: Option<(f64, f64)>,
    /// The new gamma exponent when the Gamma marker (shown for
    /// [`Normalization::Gamma`] only) was dragged this frame.
    pub dragged_gamma: Option<f64>,
}

impl HistogramColorBar {
    /// A histogram colorbar for `colormap`, taking the levels from the colormap's
    /// `vmin`/`vmax` and the data range likewise (override with the builders).
    pub fn new(colormap: Colormap) -> Self {
        let (vmin, vmax) = (colormap.vmin, colormap.vmax);
        Self {
            colormap,
            data_range: (vmin, vmax),
            histogram: None,
            vmin,
            vmax,
            bar_bounds: None,
        }
    }

    /// Set the image's value range (builder form).
    pub fn with_data_range(mut self, range: (f64, f64)) -> Self {
        self.data_range = range;
        self
    }

    /// Set the value-distribution histogram (builder form).
    pub fn with_histogram(mut self, histogram: Option<(Vec<u64>, Vec<f64>)>) -> Self {
        self.histogram = histogram;
        self
    }

    /// Set the current levels (builder form).
    pub fn with_levels(mut self, vmin: f64, vmax: f64) -> Self {
        self.vmin = vmin;
        self.vmax = vmax;
        self
    }

    /// Pin the gradient strip (and histogram/handles) to absolute screen
    /// `(top, bottom)`, so the bar lines up with the owning image's data-area
    /// guides instead of filling its allocated box (builder form).
    pub fn with_bar_bounds(mut self, top: f32, bottom: f32) -> Self {
        self.bar_bounds = Some((top, bottom));
        self
    }

    /// Paint the histogram + gradient + draggable handles into a `desired`-sized
    /// region of `ui` and report any handle drag this frame. The column senses
    /// clicks so a right-click opens the Auto-range context menu.
    pub fn ui(&self, ui: &mut egui::Ui, desired: Vec2) -> HistogramColorBarResponse {
        let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
        self.show_in(ui, rect, response)
    }

    /// Render at an explicit `rect` instead of allocating from the layout cursor,
    /// for embedding in a fixed gutter — e.g. a plot's colorbar region in
    /// [`crate::widget::plot_widget::PlotView`]. Same interaction and paint as
    /// [`Self::ui`]; pair with [`Self::with_bar_bounds`] when the gutter is taller
    /// than the data area it should track.
    pub fn ui_at(&self, ui: &egui::Ui, rect: Rect) -> HistogramColorBarResponse {
        let response = ui.interact(
            rect,
            ui.scope_id().with("histogram_colorbar"),
            Sense::click(),
        );
        self.show_in(ui, rect, response)
    }

    fn show_in(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        response: egui::Response,
    ) -> HistogramColorBarResponse {
        let norm = self.colormap.normalization;
        let min_id = response.id.with("hcb_min");
        let max_id = response.id.with("hcb_max");
        // silx rescales its histogram plot when a marker is released
        // (`markerMoved`, ColormapDialog.py:616): the axis the user grabbed
        // holds until then.
        let axis_id = response.id.with("hcb_axis");
        let dragging = ui.ctx().is_being_dragged(min_id) || ui.ctx().is_being_dragged(max_id);
        let held = dragging
            .then(|| ui.data(|d| d.get_temp::<(f64, f64)>(axis_id)))
            .flatten();
        // silx's histogram is binned from the smallest positive value under
        // log, so its first positive edge is that value.
        let positive = self
            .histogram
            .as_ref()
            .and_then(|(_, edges)| first_valid_bin(edges, Normalization::Log).map(|i| edges[i]));
        let (lo, hi) = held.unwrap_or_else(|| {
            let levels = [self.vmin, self.vmax];
            let span = axis_span(self.data_range, positive, levels, norm);
            axis_range(span, norm)
        });
        ui.data_mut(|d| d.insert_temp(axis_id, (lo, hi)));

        // Vertical span of the strip: the caller-pinned bounds (the image's
        // data-area guides) when given, else the allocated box inset by V_INSET.
        // Independent of the (horizontal) label gutter, so resolved first.
        let (bar_top, bar_bottom) = match self.bar_bounds {
            Some((t, b)) => (t.max(rect.top()), b.min(rect.bottom())),
            None => (rect.top() + V_INSET, rect.bottom() - V_INSET),
        };
        let bar_height = (bar_bottom - bar_top).max(1.0);

        let vmin_frac = value_to_frac(self.vmin, lo, hi, norm);
        let vmax_frac = value_to_frac(self.vmax, lo, hi, norm);
        let y_of_frac = |f: f64| bar_bottom - (f as f32) * bar_height;

        // Per-handle drag (stable ids let egui track the grabbed handle across
        // frames; the widget itself stays stateless, like ColorBarWidget). The
        // grab band spans the full column width at the handle's y; this is also
        // why the drag is resolved before the (horizontal) label gutter below.
        let grab = |y: f32| {
            Rect::from_min_max(
                pos2(rect.left(), y - HANDLE_GRAB_HALF),
                pos2(rect.right(), y + HANDLE_GRAB_HALF),
            )
        };
        // silx ColormapDialog: markers are draggable only if the colormap is editable.
        let sense = if self.colormap.is_editable() {
            Sense::drag()
        } else {
            Sense::hover()
        };
        let min_resp = ui.interact(grab(y_of_frac(vmin_frac)), min_id, sense);
        let max_resp = ui.interact(grab(y_of_frac(vmax_frac)), max_id, sense);

        let mut dragged_levels = None;
        let mut dragged_gamma = None;
        let frac_at = |y: f32| ((bar_bottom - y) / bar_height).clamp(0.0, 1.0) as f64;
        if min_resp.dragged()
            && let Some(p) = min_resp.interact_pointer_pos()
        {
            let v = frac_to_value(frac_at(p.y), lo, hi, norm);
            dragged_levels = Some(apply_handle_drag(
                Handle::Min,
                v,
                self.vmin,
                self.vmax,
                lo,
                hi,
            ));
        } else if max_resp.dragged()
            && let Some(p) = max_resp.interact_pointer_pos()
        {
            let v = frac_to_value(frac_at(p.y), lo, hi, norm);
            dragged_levels = Some(apply_handle_drag(
                Handle::Max,
                v,
                self.vmin,
                self.vmax,
                lo,
                hi,
            ));
        }
        if norm == Normalization::Gamma {
            let gamma_pos = gamma_marker_value(self.vmin, self.vmax, self.colormap.gamma as f64);
            let gamma_resp = ui.interact(
                grab(y_of_frac(value_to_frac(gamma_pos, lo, hi, norm))),
                response.id.with("hcb_gamma"),
                Sense::drag(),
            );
            if gamma_resp.dragged()
                && let Some(p) = gamma_resp.interact_pointer_pos()
            {
                // silx `_plotGammaMarkerConstraint`: the marker stays in [vmin, vmax].
                let v = frac_to_value(frac_at(p.y), lo, hi, norm)
                    .clamp(self.vmin.min(self.vmax), self.vmax);
                dragged_gamma = Some(gamma_from_marker(v, self.vmin, self.vmax));
            }
            if gamma_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
        }
        if self.colormap.is_editable() && (min_resp.hovered() || max_resp.hovered()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }

        // Right-click context menu (pyqtgraph `HistogramLUTItem` autoLevel):
        // "Auto range" resets the levels to the data extremes. The choice flows
        // through the same `dragged_levels` channel as a handle drag, so every
        // level change reaches the owner through one apply path.
        response.context_menu(|ui| {
            if ui.button("Auto range").clicked() {
                if let Some(levels) = auto_levels(self.data_range, positive, norm) {
                    dragged_levels = Some(levels);
                }
                ui.close();
            }
        });

        // Paint at the live (post-drag) levels so there is no one-frame lag.
        let (draw_vmin, draw_vmax) = dragged_levels.unwrap_or((self.vmin, self.vmax));

        // Reserve the label gutter from the *measured* width of the labels that
        // will actually be drawn (the post-drag values). This only places the
        // gradient strip so the labels normally sit clear of it — the no-clip
        // guarantee does NOT depend on it: labels are right-anchored at the
        // column's right edge (see `paint_handle`), so an unexpectedly wide
        // label overlaps leftward instead of clipping. A representative
        // scientific label is a floor so the strip is stable (no horizontal
        // jiggle) across drags.
        let font = FontId::proportional(FONT_SIZE);
        let measure = |s: String| {
            ui.painter()
                .layout_no_wrap(s, font.clone(), Color32::WHITE)
                .size()
                .x
        };
        let label_reserve = measure("-8.88e-88".to_owned())
            .max(measure(format_end_label(draw_vmin)))
            .max(measure(format_end_label(draw_vmax)))
            .max(MIN_LABEL_WIDTH)
            + GAP;

        // Layout: [ histogram | gradient strip | value labels ].
        let bar_left = (rect.right() - label_reserve - GAP - BAR_THICKNESS).max(rect.left());
        let bar_rect = Rect::from_min_max(
            pos2(bar_left, bar_top),
            pos2(bar_left + BAR_THICKNESS, bar_bottom),
        );
        let hist_rect = Rect::from_min_max(pos2(rect.left(), bar_top), pos2(bar_left, bar_bottom));

        if ui.is_rect_visible(rect) {
            let draw_gamma = dragged_gamma.unwrap_or(self.colormap.gamma as f64);
            self.paint(
                ui, rect, bar_rect, hist_rect, lo, hi, draw_vmin, draw_vmax, draw_gamma,
            );
        }

        HistogramColorBarResponse {
            response,
            dragged_levels,
            dragged_gamma,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        bar_rect: Rect,
        hist_rect: Rect,
        lo: f64,
        hi: f64,
        draw_vmin: f64,
        draw_vmax: f64,
        draw_gamma: f64,
    ) {
        let norm = self.colormap.normalization;
        // The bar sits in the plot's colorbar column, on the plot's palette.
        let fg = crate::widget::palette::fusion_visuals().text_color();
        let painter = ui.painter_at(rect);
        let y_of = |v: f64| {
            bar_rect.bottom() - (value_to_frac(v, lo, hi, norm) as f32) * bar_rect.height()
        };

        // 1) Histogram bars, growing leftward from the gradient strip.
        if let Some((counts, edges)) = &self.histogram {
            let first = first_valid_bin(edges, norm);
            // The kept bins set the scale, like silx's clipped histogram.
            let max_count = counts
                .iter()
                .skip(first.unwrap_or(0))
                .copied()
                .max()
                .unwrap_or(0);
            if let (Some(first), true) = (first, max_count > 0 && hist_rect.width() > 0.0) {
                let hist_fill = fg.gamma_multiply(0.40);
                let w = hist_rect.width();
                for (i, &c) in counts.iter().enumerate().skip(first) {
                    if c == 0 {
                        continue;
                    }
                    let (e0, e1) = (edges[i], edges[i + 1]);
                    let (ya, yb) = (y_of(e0), y_of(e1));
                    let (top, bot) = (ya.min(yb), ya.max(yb));
                    let len = (c as f32 / max_count as f32) * w;
                    let bar = Rect::from_min_max(
                        pos2(hist_rect.right() - len, top),
                        pos2(hist_rect.right(), bot),
                    );
                    painter.rect_filled(bar, egui::CornerRadius::ZERO, hist_fill);
                }
            }
        }

        // 2) Gradient strip: per-row color = colormap.normalize(value), which
        // saturates outside [vmin, vmax] and follows the normalization between.
        let height = bar_rect.height();
        let steps = height.ceil().max(1.0) as usize;
        for i in 0..steps {
            let y0 = bar_rect.top() + i as f32;
            let frac = ((height - i as f32 - 0.5) / height).clamp(0.0, 1.0) as f64;
            let value = frac_to_value(frac, lo, hi, norm);
            let idx =
                ((self.colormap.normalize(value) * 255.0).round() as i32).clamp(0, 255) as usize;
            let c = self.colormap.sample(idx, 256);
            painter.rect_filled(
                Rect::from_min_max(pos2(bar_rect.left(), y0), pos2(bar_rect.right(), y0 + 1.0)),
                egui::CornerRadius::ZERO,
                Color32::from_rgb(c[0], c[1], c[2]),
            );
        }
        painter.rect_stroke(
            bar_rect,
            egui::CornerRadius::ZERO,
            Stroke::new(1.0_f32, fg),
            egui::StrokeKind::Inside,
        );

        // 3) Handles + value labels. Labels anchor to the column's right edge.
        let columns = HandleColumns {
            bar_rect,
            hist_left: hist_rect.left(),
            label_right: rect.right() - GAP,
        };
        self.paint_handle(&painter, &columns, y_of(draw_vmax), draw_vmax, fg);
        self.paint_handle(&painter, &columns, y_of(draw_vmin), draw_vmin, fg);
        if norm == Normalization::Gamma {
            // silx's blue "Gamma" marker.
            let y = y_of(gamma_marker_value(draw_vmin, draw_vmax, draw_gamma));
            let blue = Color32::from_rgb(0, 0, 255);
            painter.line_segment(
                [pos2(columns.hist_left, y), pos2(bar_rect.right(), y)],
                Stroke::new(1.5_f32, blue),
            );
            painter.text(
                pos2(columns.hist_left + 2.0, y - 1.0),
                egui::Align2::LEFT_BOTTOM,
                "Gamma",
                FontId::proportional(FONT_SIZE),
                blue,
            );
        }
    }

    /// Draw one level handle: a line across the histogram + strip, a right-
    /// pointing triangle at the strip's left edge, and the level value label.
    fn paint_handle(
        &self,
        painter: &egui::Painter,
        columns: &HandleColumns,
        y: f32,
        value: f64,
        fg: Color32,
    ) {
        let bar_rect = columns.bar_rect;
        // High-contrast accent visible over any gradient color.
        let accent = Color32::from_rgb(20, 130, 240);
        let outline = Color32::WHITE;
        painter.line_segment(
            [pos2(columns.hist_left, y), pos2(bar_rect.right(), y)],
            Stroke::new(1.5_f32, accent),
        );
        let tri = vec![
            pos2(bar_rect.left() - 2.0 * HANDLE_TRI, y - HANDLE_TRI),
            pos2(bar_rect.left() - 2.0 * HANDLE_TRI, y + HANDLE_TRI),
            pos2(bar_rect.left(), y),
        ];
        painter.add(Shape::convex_polygon(
            tri,
            accent,
            Stroke::new(1.0_f32, outline),
        ));

        // Value label right of the strip, clamped inside the bar span. RIGHT-
        // anchored at the column's right edge: the text grows leftward, so no
        // formatted width can ever pass the edge (left-anchored growth was the
        // structural cause of drag-time clipping — e.g. "0" widening to
        // "5.74e-2" mid-drag).
        let font = FontId::proportional(FONT_SIZE);
        let galley = painter.layout_no_wrap(format_end_label(value), font, fg);
        let half_h = galley.size().y * 0.5;
        let cy =
            crate::widget::chrome::clamp_label_center(y, bar_rect.top(), bar_rect.bottom(), half_h);
        painter.galley(
            pos2(columns.label_right - galley.size().x, cy - half_h),
            galley,
            fg,
        );
    }
}

/// Horizontal geometry shared by both handle draws: the gradient strip, the
/// histogram's left edge (where the level line starts), and the right edge the
/// value labels anchor to.
struct HandleColumns {
    bar_rect: Rect,
    hist_left: f32,
    label_right: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    // ── axis_range ──────────────────────────────────────────────────────

    #[test]
    fn axis_range_pads_the_span_as_silx_data_margins() {
        // Limits read off silx's ColormapDialog histogram plot.
        let n = Normalization::Linear;
        let log = Normalization::Log;
        for (range, norm, want) in [
            ((2.0, 8.0), n, (1.25, 8.75)),
            ((5.0, 5.0), n, (4.375, 5.625)),
            ((-5.0, -5.0), n, (-5.625, -4.375)),
            ((0.0, 0.0), n, (-0.125, 0.125)),
            ((10.0, 100.0), log, (7.498942093324558, 133.3521432163324)),
        ] {
            let (lo, hi) = axis_range(range, norm);
            assert!(
                (lo - want.0).abs() < 1e-9 && (hi - want.1).abs() < 1e-9,
                "{range:?} {norm:?}: ({lo}, {hi}) vs {want:?}"
            );
        }
    }

    #[test]
    fn axis_range_degenerate_log_widens_before_the_margins() {
        // silx `checkAxisLimits`: (0.9 v, 1.1 v), then 0.125 of that in log10.
        let (lo, hi) = axis_range((5.0, 5.0), Normalization::Log);
        let (a, b) = (4.5_f64.log10(), 5.5_f64.log10());
        let pad = 0.125 * (b - a);
        assert!((lo.log10() - (a - pad)).abs() < 1e-12, "{lo}");
        assert!((hi.log10() - (b + pad)).abs() < 1e-12, "{hi}");
    }

    #[test]
    fn axis_range_swaps_reversed_input() {
        let (lo, hi) = axis_range((10.0, 2.0), Normalization::Linear);
        assert!(lo < hi);
        assert!(lo < 2.0 && hi > 10.0);
    }

    #[test]
    fn axis_range_log_floors_nonpositive_lo_positive() {
        let (lo, hi) = axis_range((-5.0, 1000.0), Normalization::Log);
        assert!(lo > 0.0, "log lo must be positive, got {lo}");
        assert!(hi > 1000.0);
    }

    #[test]
    fn axis_range_log_all_nonpositive_falls_back() {
        let (lo, hi) = axis_range((-5.0, -1.0), Normalization::Log);
        // silx's default limits 1..100, padded.
        assert!((lo - 10f64.powf(-0.25)).abs() < 1e-12, "{lo}");
        assert!((hi - 10f64.powf(2.25)).abs() < 1e-9, "{hi}");
    }

    #[test]
    fn the_axis_is_logarithmic_only_under_log() {
        use Normalization::{Arcsinh, Gamma, Sqrt};
        for norm in [Sqrt, Arcsinh, Gamma] {
            assert_eq!(axis_range((2.0, 8.0), norm), (1.25, 8.75), "{norm:?}");
            assert_eq!(value_to_frac(5.0, 0.0, 10.0, norm), 0.5, "{norm:?}");
            assert_eq!(frac_to_value(0.25, -2.0, 6.0, norm), 0.0, "{norm:?}");
        }
        // A linear axis has a place for a negative level under sqrt too.
        assert_eq!(
            axis_span((0.0, 10.0), None, [-4.0, 8.0], Sqrt),
            (-4.0, 10.0)
        );
    }

    // ── value_to_frac / frac_to_value ───────────────────────────────────

    #[test]
    fn value_to_frac_linear_endpoints_and_mid() {
        let n = Normalization::Linear;
        assert!((value_to_frac(0.0, 0.0, 10.0, n) - 0.0).abs() < 1e-12);
        assert!((value_to_frac(10.0, 0.0, 10.0, n) - 1.0).abs() < 1e-12);
        assert!((value_to_frac(5.0, 0.0, 10.0, n) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn value_to_frac_clamps_outside_axis() {
        let n = Normalization::Linear;
        assert_eq!(value_to_frac(-5.0, 0.0, 10.0, n), 0.0);
        assert_eq!(value_to_frac(15.0, 0.0, 10.0, n), 1.0);
    }

    #[test]
    fn value_frac_round_trips_linear_log_sqrt() {
        for (n, lo, hi, v) in [
            (Normalization::Linear, 0.0, 10.0, 3.0),
            (Normalization::Log, 1.0, 1000.0, 50.0),
            (Normalization::Sqrt, 0.0, 100.0, 25.0),
        ] {
            let f = value_to_frac(v, lo, hi, n);
            let back = frac_to_value(f, lo, hi, n);
            assert!((back - v).abs() < 1e-6 * v.max(1.0), "{n:?}: {back} vs {v}");
        }
    }

    #[test]
    fn value_to_frac_log_is_geometric_midpoint() {
        // On a log axis [1, 100], value 10 is the geometric midpoint -> frac 0.5.
        let f = value_to_frac(10.0, 1.0, 100.0, Normalization::Log);
        assert!((f - 0.5).abs() < 1e-9, "{f}");
    }

    #[test]
    fn frac_to_value_degenerate_axis_returns_lo() {
        assert_eq!(frac_to_value(0.7, 5.0, 5.0, Normalization::Linear), 5.0);
    }

    // ── hit_handle ──────────────────────────────────────────────────────

    #[test]
    fn first_valid_bin_clips_edges_the_norm_rejects() {
        let edges = [-2.0, -1.0, 0.0, 1.0, 2.0];
        // Log needs a lower edge > 0: bins 0..=2 start at -2, -1, 0.
        assert_eq!(first_valid_bin(&edges, Normalization::Log), Some(3));
        // Sqrt accepts 0.
        assert_eq!(first_valid_bin(&edges, Normalization::Sqrt), Some(2));
        assert_eq!(first_valid_bin(&edges, Normalization::Linear), Some(0));
        // silx: all lower edges invalid -> no histogram.
        assert_eq!(
            first_valid_bin(&[-3.0, -2.0, -1.0], Normalization::Log),
            None
        );
    }

    #[test]
    fn hit_handle_picks_nearest_within_tol() {
        assert_eq!(hit_handle(0.21, 0.2, 0.8, 0.05), Some(Handle::Min));
        assert_eq!(hit_handle(0.79, 0.2, 0.8, 0.05), Some(Handle::Max));
        assert_eq!(hit_handle(0.5, 0.2, 0.8, 0.05), None);
    }

    #[test]
    fn hit_handle_both_in_tol_takes_the_max_marker_like_silx() {
        // silx `_getMarkerAt` returns the top-most marker under the pointer, and
        // "Max" is added after "Min": it wins whenever both are in reach, nearer
        // or not — including when vmin == vmax.
        assert_eq!(hit_handle(0.52, 0.48, 0.53, 0.1), Some(Handle::Max));
        assert_eq!(hit_handle(0.49, 0.48, 0.53, 0.1), Some(Handle::Max));
        assert_eq!(hit_handle(0.5, 0.5, 0.5, 0.05), Some(Handle::Max));
    }

    // ── auto_range_levels ───────────────────────────────────────────────

    #[test]
    fn auto_range_levels_returns_data_extremes() {
        assert_eq!(auto_range_levels((-0.45, 1.02)), Some((-0.45, 1.02)));
    }

    #[test]
    fn auto_range_levels_swaps_reversed_range() {
        assert_eq!(auto_range_levels((9.0, 1.0)), Some((1.0, 9.0)));
    }

    #[test]
    fn auto_range_levels_rejects_degenerate_and_non_finite() {
        assert_eq!(auto_range_levels((5.0, 5.0)), None);
        assert_eq!(auto_range_levels((f64::NAN, 1.0)), None);
        assert_eq!(auto_range_levels((0.0, f64::INFINITY)), None);
    }

    // ── apply_handle_drag ───────────────────────────────────────────────

    #[test]
    fn apply_handle_drag_min_clamps_to_lo_and_below_vmax() {
        // Drag min below lo -> clamps to lo; vmax untouched.
        let (a, b) = apply_handle_drag(Handle::Min, -100.0, 2.0, 8.0, 0.0, 10.0);
        assert_eq!((a, b), (0.0, 8.0));
        // Drag min up past vmax -> stops at vmax itself (silx
        // `_plotMinMarkerConstraint`: `min(x, vmax)`, no separation).
        let (a, b) = apply_handle_drag(Handle::Min, 20.0, 2.0, 8.0, 0.0, 10.0);
        assert_eq!((a, b), (8.0, 8.0));
    }

    #[test]
    fn apply_handle_drag_max_clamps_to_hi_and_above_vmin() {
        // Drag max above hi -> clamps to hi; vmin untouched.
        let (a, b) = apply_handle_drag(Handle::Max, 100.0, 2.0, 8.0, 0.0, 10.0);
        assert_eq!((a, b), (2.0, 10.0));
        // Drag max down past vmin -> stops at vmin itself (silx
        // `_plotMaxMarkerConstraint`: `max(x, vmin)`).
        let (a, b) = apply_handle_drag(Handle::Max, -5.0, 2.0, 8.0, 0.0, 10.0);
        assert_eq!((a, b), (2.0, 2.0));
    }

    #[test]
    fn apply_handle_drag_does_not_panic_when_levels_touch_lo() {
        // vmax already at lo: upper bound is max(vmax-sep, lo) == lo, clamp(lo,lo).
        let (a, b) = apply_handle_drag(Handle::Min, 5.0, 0.0, 0.0, 0.0, 10.0);
        assert_eq!(a, 0.0);
        assert_eq!(b, 0.0);
    }

    #[test]
    fn apply_handle_drag_keeps_the_levels_ordered_when_both_are_off_the_axis() {
        // Both levels above the axis: max stops at vmin, not at `hi`.
        let (a, b) = apply_handle_drag(Handle::Max, 9.0, 20.0, 30.0, 0.0, 10.0);
        assert_eq!((a, b), (20.0, 20.0));
        // Both below: min stops at vmax, not at `lo`.
        let (a, b) = apply_handle_drag(Handle::Min, 1.0, -30.0, -20.0, 0.0, 10.0);
        assert_eq!((a, b), (-20.0, -20.0));
    }

    /// Drag from `from` through `to` on a bar spanning y 20..220 over the data
    /// 0..10, feeding each reported level pair back; returns the final pair.
    fn drag_levels(mut levels: (f64, f64), from: f32, to: &[f32]) -> (f64, f64) {
        use egui::{Event, PointerButton};
        let ctx = egui::Context::default();
        let gutter = Rect::from_min_max(pos2(10.0, 10.0), pos2(70.0, 230.0));
        let from = pos2(40.0, from);
        let press = Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let moves = to.iter().map(|&y| Event::PointerMoved(pos2(40.0, y)));
        for event in [Event::PointerMoved(from), press].into_iter().chain(moves) {
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                let bar = HistogramColorBar::new(Colormap::viridis(levels.0, levels.1))
                    .with_data_range((0.0, 10.0))
                    .with_bar_bounds(20.0, 220.0);
                levels = bar.ui_at(ui, gutter).dragged_levels.unwrap_or(levels);
            });
        }
        levels
    }

    #[test]
    fn the_axis_covers_levels_outside_the_data_so_both_handles_can_be_grabbed() {
        // Data 0..10, levels 20..30: the axis is 0..30 padded by 3.75, so Min
        // sits at 20 and Max at 30, apart.
        let y_of = |v: f64| 220.0 - 200.0 * ((v + 3.75) / 37.5) as f32;
        let (vmin, vmax) = drag_levels((20.0, 30.0), y_of(20.0), &[200.0, y_of(5.0)]);
        assert!((vmin - 5.0).abs() < 1e-4, "{vmin}");
        assert_eq!(vmax, 30.0);
    }

    #[test]
    fn the_axis_holds_while_a_handle_is_dragged() {
        // Held past the top, Max stays at the grabbed axis's end; an axis
        // following the level would creep outward frame after frame.
        let (_, vmax) = drag_levels((0.0, 10.0), 220.0 - 200.0 * (11.25 / 12.5), &[10.0; 5]);
        assert!((vmax - 11.25).abs() < 1e-9, "{vmax}");
    }

    // ── widget plumbing ─────────────────────────────────────────────────

    #[test]
    fn new_takes_levels_from_colormap() {
        let w = HistogramColorBar::new(Colormap::viridis(2.0, 9.0));
        assert_eq!((w.vmin, w.vmax), (2.0, 9.0));
        assert_eq!(w.data_range, (2.0, 9.0));
        assert!(w.histogram.is_none());
    }

    #[test]
    fn builders_set_range_histogram_levels() {
        let w = HistogramColorBar::new(Colormap::viridis(0.0, 1.0))
            .with_data_range((-1.0, 5.0))
            .with_histogram(Some((vec![1, 2], vec![0.0, 1.0, 2.0])))
            .with_levels(0.5, 4.0);
        assert_eq!(w.data_range, (-1.0, 5.0));
        assert_eq!(w.vmin, 0.5);
        assert_eq!(w.vmax, 4.0);
        assert!(w.histogram.is_some());
        assert!(w.bar_bounds.is_none());
    }

    #[test]
    fn with_bar_bounds_sets_strip_span() {
        let w = HistogramColorBar::new(Colormap::viridis(0.0, 1.0)).with_bar_bounds(120.0, 480.0);
        assert_eq!(w.bar_bounds, Some((120.0, 480.0)));
    }

    // ── headless paint path (egui painter only, no GPU) ─────────────────

    #[test]
    fn ui_paints_without_panicking() {
        // Exercises the full ui() render path (gradient loop, histogram bars,
        // handles, labels, per-handle interact) headlessly; no input, so no drag.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let bar = HistogramColorBar::new(Colormap::viridis(0.0, 1.0))
                .with_data_range((0.0, 1.0))
                .with_histogram(Some((vec![3, 7, 2], vec![0.0, 0.33, 0.66, 1.0])))
                .with_levels(0.2, 0.8);
            let resp = bar.ui(ui, egui::vec2(150.0, 300.0));
            assert!(resp.dragged_levels.is_none());
        });
    }

    #[test]
    fn ui_with_pinned_bounds_paints_within_box() {
        // Pinned bounds inset well inside the allocated box: the strip aligns to
        // the bounds (image data-area guides) and nothing panics / clips.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let origin = ui.max_rect().top();
            let bar = HistogramColorBar::new(Colormap::viridis(0.0, 1.0))
                .with_data_range((0.0, 1.0))
                .with_histogram(Some((vec![3, 7, 2], vec![0.0, 0.33, 0.66, 1.0])))
                .with_levels(0.2, 0.8)
                .with_bar_bounds(origin + 40.0, origin + 260.0);
            let _ = bar.ui(ui, egui::vec2(170.0, 300.0));
        });
    }

    #[test]
    fn ui_at_renders_at_explicit_rect_without_panic() {
        // Embedded form: render into a fixed gutter rect (as PlotView does for a
        // chrome colorbar) rather than allocating from the layout cursor.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let origin = ui.max_rect().left_top();
            let gutter = Rect::from_min_max(
                pos2(origin.x + 300.0, origin.y + 20.0),
                pos2(origin.x + 470.0, origin.y + 320.0),
            );
            let bar = HistogramColorBar::new(Colormap::viridis(0.0, 1.0))
                .with_data_range((0.0, 1.0))
                .with_histogram(Some((vec![3, 7, 2], vec![0.0, 0.33, 0.66, 1.0])))
                .with_levels(0.2, 0.8)
                .with_bar_bounds(gutter.top(), gutter.bottom());
            let _ = bar.ui_at(ui, gutter);
        });
    }

    #[test]
    fn ui_scientific_notation_levels_paint_within_box() {
        // The reported case: a level small enough to format as "6.20e-2" (silx
        // %.2e). The label gutter is measured from the drawn value, so the wide
        // scientific label must lay out inside the column without panicking.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let bar = HistogramColorBar::new(Colormap::viridis(0.062, 1.0))
                .with_data_range((0.0, 1.0))
                .with_histogram(Some((vec![9, 4, 1], vec![0.0, 0.33, 0.66, 1.0])))
                .with_levels(0.062, 1.0);
            let _ = bar.ui(ui, egui::vec2(175.0, 320.0));
        });
    }

    #[test]
    fn labels_never_pass_the_column_right_edge() {
        // Structural invariant: value labels are RIGHT-anchored at the column's
        // right edge, so no formatted width can clip there — the drag-time
        // regression where "0" widening to "5.74e-2" overran the rect. Render a
        // wide scientific level and assert every painted text shape ends at or
        // before the column edge. The column is made NARROWER than the floor
        // label reserve, so the old left-anchored placement (bar right + GAP)
        // would overrun the edge — the test discriminates, not just documents.
        fn text_right_edges(shape: &egui::Shape, out: &mut Vec<f32>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.pos.x + t.galley.size().x),
                egui::Shape::Vec(v) => v.iter().for_each(|s| text_right_edges(s, out)),
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        let mut gutter = Rect::NOTHING;
        let output = ctx.run_headless(egui::RawInput::default(), |ui| {
            let origin = ui.max_rect().left_top();
            gutter = Rect::from_min_max(
                pos2(origin.x + 10.0, origin.y + 10.0),
                pos2(origin.x + 70.0, origin.y + 310.0),
            );
            let bar = HistogramColorBar::new(Colormap::viridis(0.0574, 1.0))
                .with_data_range((0.0, 1.0))
                .with_histogram(Some((vec![9, 4, 1], vec![0.0, 0.33, 0.66, 1.0])))
                .with_levels(0.0574, 1.0);
            let _ = bar.ui_at(ui, gutter);
        });

        let mut rights = Vec::new();
        for clipped in &output.shapes {
            text_right_edges(&clipped.shape, &mut rights);
        }
        assert!(
            rights.len() >= 2,
            "expected at least the two level labels, got {}",
            rights.len()
        );
        for r in rights {
            assert!(
                r <= gutter.right() + 0.5,
                "label right edge {r} passes the column edge {}",
                gutter.right()
            );
        }
    }

    /// Drag the vmin handle (levels 0.25..1.0 on a 0..1 axis, bar y 20..220)
    /// from its position up to the half-way y; returns the last frame's
    /// `dragged_levels`.
    fn drag_min_handle(colormap: Colormap) -> Option<(f64, f64)> {
        use egui::{Event, PointerButton};
        let ctx = egui::Context::default();
        let gutter = Rect::from_min_max(pos2(10.0, 10.0), pos2(70.0, 230.0));
        // 0.25 on the axis -0.125..1.125.
        let from = pos2(40.0, 160.0);
        let to = pos2(40.0, 120.0);
        let mut last = None;
        let frames = [
            vec![Event::PointerMoved(from)],
            vec![Event::PointerButton {
                pos: from,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![Event::PointerMoved(pos2(40.0, 140.0))],
            vec![Event::PointerMoved(to)],
        ];
        for events in frames {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                let bar = HistogramColorBar::new(colormap.clone())
                    .with_data_range((0.0, 1.0))
                    .with_levels(0.25, 1.0)
                    .with_bar_bounds(20.0, 220.0);
                last = bar.ui_at(ui, gutter).dragged_levels;
            });
        }
        last
    }

    #[test]
    fn dragging_the_min_handle_reports_the_new_level() {
        let (vmin, vmax) = drag_min_handle(Colormap::viridis(0.25, 1.0)).expect("drag reported");
        assert!((vmin - 0.5).abs() < 1e-6, "vmin {vmin}");
        assert_eq!(vmax, 1.0);
    }

    /// silx bins a log histogram from the smallest positive value
    /// (ColormapDialog.py:1255-1291), which bounds the plot where the data
    /// reaches zero or below.
    #[test]
    fn a_log_axis_over_data_reaching_below_zero_starts_at_the_smallest_positive() {
        use egui::{Event, PointerButton};
        let data = [-5.0, 0.0, 0.5, 1000.0];
        let histogram = crate::core::histogram::compute_histogram(&data, None, true);
        let mut cm = Colormap::viridis(10.0, 100.0);
        cm.normalization = Normalization::Log;
        let ctx = egui::Context::default();
        let gutter = Rect::from_min_max(pos2(10.0, 10.0), pos2(70.0, 230.0));
        // 10 on the padded axis; the drag goes past the bottom of the bar.
        let (lo, hi) = axis_range((0.5, 1000.0), Normalization::Log);
        let at = value_to_frac(10.0, lo, hi, Normalization::Log) as f32;
        let from = pos2(40.0, 220.0 - 200.0 * at);
        let press = Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        let to = [200.0, 229.0].map(|y| Event::PointerMoved(pos2(40.0, y)));
        let mut last = None;
        for event in [Event::PointerMoved(from), press].into_iter().chain(to) {
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                let bar = HistogramColorBar::new(cm.clone())
                    .with_data_range((-5.0, 1000.0))
                    .with_histogram(histogram.clone())
                    .with_bar_bounds(20.0, 220.0);
                last = bar.ui_at(ui, gutter).dragged_levels;
            });
        }
        let (vmin, _) = last.expect("drag reported");
        assert!((vmin / lo - 1.0).abs() < 1e-9, "{vmin} vs {lo}");
    }

    /// The levels "Auto range" picked from the context menu sets under Log.
    fn log_auto_range(data: &[f64], data_range: (f64, f64)) -> Option<(f64, f64)> {
        use egui_kittest::{Harness, kittest::Queryable};
        // No samples: a bar given a data range and no histogram.
        let histogram = crate::core::histogram::compute_histogram(data, None, true);
        let mut cm = Colormap::viridis(10.0, 100.0);
        cm.normalization = Normalization::Log;
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                move |ui, picked: &mut Option<(f64, f64)>| {
                    let bar = HistogramColorBar::new(cm.clone())
                        .with_data_range(data_range)
                        .with_histogram(histogram.clone());
                    let response = bar.ui(ui, egui::vec2(60.0, 220.0));
                    *picked = response.dragged_levels.or(*picked);
                },
                None,
            );
        harness.run();
        // Clear of both level handles on each axis tested.
        let at = pos2(30.0, 60.0);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerMoved(at));
            harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Default::default(),
            });
        }
        harness.run();
        harness.get_by_label("Auto range").click();
        harness.run();
        *harness.state()
    }

    #[test]
    fn auto_range_on_a_log_axis_starts_at_the_smallest_positive() {
        let (vmin, vmax) =
            log_auto_range(&[-5.0, 0.0, 0.5, 1000.0], (-5.0, 1000.0)).expect("levels set");
        assert!((vmin / 0.5 - 1.0).abs() < 1e-9, "{vmin}");
        assert_eq!(vmax, 1000.0);
        assert_eq!(
            log_auto_range(&[0.5, 1000.0], (0.5, 1000.0)),
            Some((0.5, 1000.0))
        );
        // silx `Normalization.autoscale` with no positive value: DEFAULT_RANGE's
        // minimum, and a maximum no lower.
        assert_eq!(
            log_auto_range(&[-5.0, -1.0], (-5.0, -1.0)),
            Some((1.0, 1.0))
        );
    }

    /// silx `Normalization.autoscale` falls back bound by bound
    /// (math/colormap.py:290-297): with no positive minimum known, the minimum
    /// is `DEFAULT_RANGE`'s and the maximum the data's, no lower than it.
    #[test]
    fn auto_range_on_a_log_axis_without_a_positive_minimum_takes_the_default_one() {
        for (range, levels) in [
            ((-5.0, 1000.0), (1.0, 1000.0)),
            ((0.0, 1000.0), (1.0, 1000.0)),
            ((-5.0, 0.5), (1.0, 1.0)),
            ((-5.0, 0.0), (1.0, 1.0)),
        ] {
            assert_eq!(log_auto_range(&[], range), Some(levels), "{range:?}");
        }
        assert_eq!(log_auto_range(&[], (0.5, 1000.0)), Some((0.5, 1000.0)));
    }

    #[test]
    fn a_non_editable_colormap_cannot_be_dragged() {
        // silx ColormapDialog: `marker.setDraggable(colormap.isEditable())`.
        let mut cm = Colormap::viridis(0.25, 1.0);
        cm.set_editable(false);
        assert_eq!(drag_min_handle(cm), None);
    }

    #[test]
    fn gamma_marker_sits_where_the_normalized_ratio_is_one_half() {
        // silx `_updateGammaPosition`: posMin + range * 0.5 ** (1 / gamma).
        assert_eq!(gamma_marker_value(0.0, 10.0, 1.0), 5.0);
        assert!((gamma_marker_value(0.0, 10.0, 2.0) - 10.0 * 0.5_f64.sqrt()).abs() < 1e-12);
        // Zero or negative range: the marker sits at the minimum.
        assert_eq!(gamma_marker_value(3.0, 3.0, 2.0), 3.0);
        assert_eq!(gamma_marker_value(4.0, 3.0, 2.0), 4.0);
    }

    #[test]
    fn gamma_from_marker_inverts_the_marker_position_and_clips_like_silx() {
        let g = gamma_from_marker(gamma_marker_value(0.0, 10.0, 2.5), 0.0, 10.0);
        assert!((g - 2.5).abs() < 1e-9, "{g}");
        // `_histogramRangeMoving`: at/above vmax -> spin-box max, at/below vmin -> min.
        assert_eq!(gamma_from_marker(10.0, 0.0, 10.0), 100.0);
        assert_eq!(gamma_from_marker(0.0, 0.0, 10.0), 0.01);
        assert_eq!(gamma_from_marker(5.0, 10.0, 0.0), 1.0);
        // Clipped to the spin-box range.
        assert_eq!(gamma_from_marker(9.999999, 0.0, 10.0), 100.0);
    }

    /// Drag from y=120 (the Gamma marker for gamma 1 on 0..1, bar y 20..220 is
    /// at value 0.5) to `to_y`; returns the last frame's `dragged_gamma`.
    fn drag_gamma_marker(norm: Normalization, to_y: f32) -> Option<f64> {
        use egui::{Event, PointerButton};
        let mut cm = Colormap::viridis(0.0, 1.0);
        cm.normalization = norm;
        cm.gamma = 1.0;
        let ctx = egui::Context::default();
        let gutter = Rect::from_min_max(pos2(10.0, 10.0), pos2(70.0, 230.0));
        let from = pos2(40.0, 120.0);
        let mut last = None;
        let frames = [
            vec![Event::PointerMoved(from)],
            vec![Event::PointerButton {
                pos: from,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![Event::PointerMoved(pos2(40.0, 100.0))],
            vec![Event::PointerMoved(pos2(40.0, to_y))],
        ];
        for events in frames {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                let bar = HistogramColorBar::new(cm.clone())
                    .with_data_range((0.0, 1.0))
                    .with_levels(0.0, 1.0)
                    .with_bar_bounds(20.0, 220.0);
                last = bar.ui_at(ui, gutter).dragged_gamma;
            });
        }
        last
    }

    #[test]
    fn dragging_the_gamma_marker_reports_the_gamma_it_stands_for() {
        // y=170 is a quarter of the way up the padded axis.
        let (lo, hi) = axis_range((0.0, 1.0), Normalization::Gamma);
        let v = lo + 0.25 * (hi - lo);
        let want = 0.5_f64.ln() / v.ln();
        let g = drag_gamma_marker(Normalization::Gamma, 170.0).expect("gamma reported");
        assert!((g - want).abs() < 1e-6, "{g} vs {want}");
    }

    #[test]
    fn the_gamma_marker_exists_only_for_gamma_normalization() {
        assert_eq!(drag_gamma_marker(Normalization::Linear, 170.0), None);
    }

    #[test]
    fn ui_handles_degenerate_inputs_without_panic() {
        // All-equal data + vmin==vmax + no histogram + tiny rect: the degenerate
        // axis and clamp paths must not panic.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let bar = HistogramColorBar::new(Colormap::viridis(5.0, 5.0))
                .with_data_range((5.0, 5.0))
                .with_histogram(None)
                .with_levels(5.0, 5.0);
            let _ = bar.ui(ui, egui::vec2(80.0, 50.0));
        });
    }

    #[test]
    fn ui_log_normalization_paints_without_panic() {
        // Log colormap with a non-positive-inclusive data range exercises the
        // log positivity guards in axis_range / value_to_frac during paint.
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let cmap = Colormap::viridis(1.0, 1000.0).with_normalization(Normalization::Log);
            let bar = HistogramColorBar::new(cmap)
                .with_data_range((-2.0, 1000.0))
                .with_histogram(Some((vec![1, 5, 9], vec![1.0, 10.0, 100.0, 1000.0])))
                .with_levels(10.0, 500.0);
            let _ = bar.ui(ui, egui::vec2(150.0, 300.0));
        });
    }
}
