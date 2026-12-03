//! Standalone colorbar widget.
//!
//! [`ColorBarWidget`] paints a 256-step gradient bar from a [`Colormap`] with
//! "nice"-number / decade ticks, formatted min/max end labels, and an optional
//! rotated legend beside the bar. It is self-contained: it draws with an
//! [`egui::Painter`] only (no GPU), so its geometry/format helpers are pure and
//! unit-tested without a device.
//!
//! Faithful to silx `silx/gui/plot/ColorBar.py`:
//!
//! - the gradient strip is `ColorScaleBar` / `_ColorScale` (256 control points,
//!   `vmax` at the top, `vmin` at the bottom under the normalization);
//! - tick values use `_TickBar.computeTicks` → `ticklayout.niceNumbers` for
//!   linear/sqrt/gamma/arcsinh and `ticklayout.niceNumbersForLog10` (plus
//!   `computeLogSubTicks`) for log;
//! - tick label format follows `_TickBar._guessType` (standard `%.<nfrac>f`,
//!   else scientific `%.0e`);
//! - the min/max end labels follow `ColorScaleBar._updateMinMax`
//!   (`%.7g` when `0 <= log10(abs) < 7`, else `%.2e`);
//! - the rotated title is `_VerticalLegend` (text drawn rotated 270°).
//!
//! Deferred (see this wave's report): wiring the widget into
//! ImageView/ScatterView/chrome and tracking a plot's active item.

use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, Vec2, pos2};

use crate::core::colormap::{Colormap, Normalization};
use crate::core::plot::ColorBarSettings;
use crate::core::ticklayout::{nice_numbers, number_of_digits};

/// Orientation of the gradient bar (silx `ColorBar` is orientation-agnostic;
/// `ColorScaleBar`/`_TickBar` lay out vertically, the horizontal form mirrors
/// it across the diagonal).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorBarOrientation {
    /// `vmin` at the bottom, `vmax` at the top; ticks/labels to the right
    /// (silx default).
    #[default]
    Vertical,
    /// `vmin` at the left, `vmax` at the right; ticks/labels below.
    Horizontal,
}

/// A self-contained colorbar widget painting a [`Colormap`] gradient with ticks,
/// end labels, and an optional legend.
#[derive(Clone, Debug)]
pub struct ColorBarWidget {
    /// The colormap whose gradient and value range are displayed; `None` is
    /// silx's "no colormap" bar: a disabled outline, no ticks, empty labels.
    pub colormap: Option<Colormap>,
    /// Bar orientation.
    pub orientation: ColorBarOrientation,
    /// Legend/title drawn beside the bar (rotated when vertical). Empty hides
    /// it (silx `setLegend(None)`).
    pub legend: String,
    /// Whether the min/max end labels show (silx `setMinMaxVisible`).
    pub min_max_visible: bool,
    /// Fixed tick count; `None` derives it from [`Self::ticks_density`]
    /// (silx `_TickBar.setTicksNumber`).
    pub ticks_number: Option<usize>,
    /// Ticks per pixel used when [`Self::ticks_number`] is `None` (silx
    /// `setTicksDensity`).
    pub ticks_density: f64,
    /// Forced tick label format; `None` guesses (silx `setDisplayType`).
    pub display_type: Option<TickDisplay>,
}

/// A forced tick label format (silx `_TickBar.setDisplayType`: `'std'`/`'e'`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickDisplay {
    /// Fixed-point with the layout's fractional digits (`'std'`).
    Standard,
    /// Scientific, `{:.0e}` (`'e'`).
    Scientific,
}

/// Width of the side column of a vertical colorbar widget: silx's
/// `ColorBarWidget` as laid out in `Plot2D` (the 25 px `_ColorScale`, the
/// `_TickBar` and its labels, and the layout's contents margins), measured from
/// a silx render; `ImageView` and `Plot2D` columns are this wide.
pub(crate) const COLORBAR_WIDTH: f32 = 88.0;
/// Contents margin of silx's `ColorBarWidget` layout (Fusion's 9 px), kept
/// free on every side of the `ColorScaleBar`.
const COLORBAR_MARGIN: f32 = 9.0;
/// Width of the tick-label gutter (silx `_TickBar._WIDTH_DISP_VAL`).
const WIDTH_DISP_VAL: f32 = 45.0;
/// Tick line length in points (silx `_TickBar._LINE_WIDTH`).
const LINE_WIDTH: f32 = 10.0;
/// Gradient-strip thickness in points (silx `_ColorScale.setFixedWidth(25)`),
/// minus its 1px border on each side.
const BAR_THICKNESS: f32 = 25.0;
/// Tick label font size in pixels (silx `_TickBar._FONT_SIZE`, a pixel size).
const TICK_FONT_SIZE: f32 = 10.0;
/// The host's application font (Qt's default `QFont`, which silx's `QLabel`s
/// and `_TickBar` use) at `px` pixels; the plot font is DejaVu, the GL
/// backend's.
fn app_font(ctx: &egui::Context, px: f32) -> FontId {
    FontId::new(
        px,
        ctx.global_style().text_styles[&egui::TextStyle::Body]
            .family
            .clone(),
    )
}
/// The application font at its own size: what silx's `QLabel`s (the end
/// labels and `_VerticalLegend`) draw with.
fn label_font(ctx: &egui::Context) -> FontId {
    ctx.global_style().text_styles[&egui::TextStyle::Body].clone()
}
/// Gap between a tick mark and its label, in points.
const TICK_LABEL_GAP: f32 = 3.0;
/// Height of each min/max end-label row above and below a vertical bar: silx
/// `ColorScaleBar` grid rows 0 and 2, an 11 px `QLabel` line plus the 6 px
/// layout spacing before the scale (qtgeom: scale y=65, bar y=48).
const END_LABEL_HEIGHT: f32 = 11.0 + 6.0;
/// Margin kept free at both ends of the bar so edge tick labels fit (silx
/// `ColorScaleBar._TEXT_MARGIN`, shared by `_ColorScale` and `_TickBar`).
const TEXT_MARGIN: f32 = 5.0;
/// silx `ColorBarWidget` layout: Fusion's spacing between the scale bar and
/// the legend, and the width `_VerticalLegend` fixes itself to (the font
/// height).
const LEGEND_GAP: f32 = 6.0;
const LEGEND_WIDTH: f32 = 17.0;
/// Gradient control points (silx `ColorScaleBar._NB_CONTROL_POINTS`).
const NB_CONTROL_POINTS: usize = 256;
/// silx default tick density (`_TickBar.DEFAULT_TICK_DENSITY`): ticks per pixel.
const DEFAULT_TICK_DENSITY: f64 = 0.015;

impl ColorBarWidget {
    /// A vertical colorbar for `colormap` with no legend.
    pub fn new(colormap: Colormap) -> Self {
        Self {
            colormap: Some(colormap),
            orientation: ColorBarOrientation::Vertical,
            legend: String::new(),
            min_max_visible: true,
            ticks_number: None,
            ticks_density: DEFAULT_TICK_DENSITY,
            display_type: None,
        }
    }

    /// A colorbar with no colormap (silx `ColorScaleBar.setColormap(None)`):
    /// a disabled outline with no gradient, ticks or end-label text.
    pub fn empty() -> Self {
        Self {
            colormap: None,
            ..Self::new(Colormap::viridis(0.0, 1.0))
        }
    }

    /// Apply what a caller set on a plot's side colorbar.
    pub(crate) fn with_settings(mut self, settings: &ColorBarSettings) -> Self {
        self.legend.clone_from(&settings.legend);
        self.min_max_visible = settings.min_max_visible;
        self.ticks_number = settings.ticks_number;
        self
    }

    /// Width of a vertical bar's side column: [`COLORBAR_WIDTH`], plus the
    /// legend beside it (silx's `ColorBarWidget` grows from 88 to 111 px).
    pub(crate) fn column_width(&self) -> f32 {
        if self.legend.is_empty() {
            COLORBAR_WIDTH
        } else {
            COLORBAR_WIDTH + LEGEND_GAP + LEGEND_WIDTH
        }
    }

    /// [`Self::column_width`] inside the contents margins.
    pub(crate) fn contents_width(&self) -> f32 {
        self.column_width() - 2.0 * COLORBAR_MARGIN
    }

    /// Show or hide the min/max end labels (silx `setMinMaxVisible`).
    pub fn with_min_max_visible(mut self, visible: bool) -> Self {
        self.min_max_visible = visible;
        self
    }

    /// Fix the number of ticks, or `None` to follow the density (silx
    /// `setTicksNumber`).
    pub fn with_ticks_number(mut self, n: Option<usize>) -> Self {
        self.ticks_number = n;
        self
    }

    /// Ticks per pixel when the count is not fixed (silx `setTicksDensity`);
    /// negative values are ignored, as silx raises on them.
    pub fn with_ticks_density(mut self, density: f64) -> Self {
        if density >= 0.0 {
            self.ticks_density = density;
        }
        self
    }

    /// Force the tick label format (silx `setDisplayType`).
    pub fn with_display_type(mut self, display: Option<TickDisplay>) -> Self {
        self.display_type = display;
        self
    }

    /// The tick count for a bar `length` pixels long.
    fn nb_ticks(&self, length: f64) -> usize {
        self.ticks_number
            .unwrap_or_else(|| optimal_nb_ticks(length, self.ticks_density))
    }

    /// The colormap value at fraction `frac` along the bar (0 = `vmin`, 1 =
    /// `vmax`), clipped to `[0, 1]` — silx
    /// `_ColorScale.getValueFromRelativePosition`; `None` without a colormap.
    pub fn value_at_frac(&self, frac: f64) -> Option<f64> {
        let frac = frac.clamp(0.0, 1.0);
        let cm = self.colormap.as_ref()?;
        Some(match cm.normalization {
            // The gamma ratio is `x^gamma` on the linear range.
            Normalization::Gamma => {
                cm.vmin + (cm.vmax - cm.vmin) * frac.powf(1.0 / f64::from(cm.gamma))
            }
            norm => {
                let (lo, hi) = (norm.transform(cm.vmin), norm.transform(cm.vmax));
                norm.inverse_transform(lo + (hi - lo) * frac)
            }
        })
    }

    /// Full-precision `repr` of the `(min, max)` values, the end labels'
    /// tooltips (silx `_updateMinMax`: `setToolTip(repr(value))`).
    pub fn end_label_tooltips(&self) -> (String, String) {
        use crate::widget::stats_widget::python_repr_float as repr;
        match &self.colormap {
            Some(cm) => (repr(cm.vmin), repr(cm.vmax)),
            None => (String::new(), String::new()),
        }
    }

    /// The `(min, max)` end-label texts, `None` when hidden.
    pub(crate) fn end_label_texts(&self) -> Option<(String, String)> {
        self.min_max_visible.then(|| match &self.colormap {
            Some(cm) => (format_end_label(cm.vmin), format_end_label(cm.vmax)),
            None => (String::new(), String::new()),
        })
    }

    /// Set the orientation (builder form).
    pub fn with_orientation(mut self, orientation: ColorBarOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// Set the legend/title text (builder form). Empty hides it.
    pub fn with_legend(mut self, legend: impl Into<String>) -> Self {
        self.legend = legend.into();
        self
    }

    /// Lay the bar out as a side column filling `column` (screen coordinates)
    /// and advance `ui` past it: the one column layout `ImageView` and the
    /// plot's side colorbar share, so both get the same bar and hover tooltip.
    pub(crate) fn show_column(&self, ui: &mut egui::Ui, column: Rect) -> egui::Response {
        let inner = Rect::from_min_max(
            pos2(
                column.left() + COLORBAR_MARGIN,
                column.top() + COLORBAR_MARGIN,
            ),
            pos2(
                column.right() - COLORBAR_MARGIN,
                column.bottom() - COLORBAR_MARGIN,
            ),
        );
        ui.painter()
            .rect_filled(column, egui::CornerRadius::ZERO, Color32::WHITE);
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            self.ui(ui, inner.size())
        })
        .inner
    }

    /// Paint the colorbar into a `desired`-sized region of `ui` and return the
    /// allocated [`egui::Response`]. The gradient strip, ticks, labels, end
    /// labels, and (when set) the rotated legend are drawn inside the allotted
    /// rect; nothing is drawn outside it.
    pub fn ui(&self, ui: &mut egui::Ui, desired: Vec2) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(desired, Sense::hover());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        // silx draws with the palette's `WindowText` on white: black.
        let fg = Color32::BLACK;
        let painter = ui.painter_at(rect);
        self.paint(&painter, rect, fg);
        // Hover over the gradient shows the value under the pointer (silx
        // `_ColorScale.mouseMoveEvent`); over an end label, its full value.
        let bar_rect = self.bar_rect(self.split_legend(rect).0);
        if let Some(pos) = response.hover_pos() {
            if bar_rect.contains(pos) {
                // silx `_ColorScale._getRelativePosition`: the margin counts
                // out of the widget height, the value is clipped afterwards.
                let frac = match self.orientation {
                    ColorBarOrientation::Vertical => {
                        (bar_rect.bottom() - TEXT_MARGIN - pos.y)
                            / (bar_rect.height() - 2.0 * TEXT_MARGIN)
                    }
                    ColorBarOrientation::Horizontal => {
                        (pos.x - bar_rect.left() - TEXT_MARGIN)
                            / (bar_rect.width() - 2.0 * TEXT_MARGIN)
                    }
                };
                return match self.value_at_frac(f64::from(frac)) {
                    Some(v) => response.on_hover_text_at_pointer(
                        crate::widget::stats_widget::python_repr_float(v),
                    ),
                    None => response,
                };
            }
            if self.min_max_visible && !bar_rect.contains(pos) {
                let (lo, hi) = self.end_label_tooltips();
                let near_max = match self.orientation {
                    ColorBarOrientation::Vertical => pos.y < bar_rect.top(),
                    ColorBarOrientation::Horizontal => pos.x > bar_rect.center().x,
                };
                let on_labels = match self.orientation {
                    ColorBarOrientation::Vertical => {
                        pos.y < bar_rect.top() || pos.y > bar_rect.bottom()
                    }
                    ColorBarOrientation::Horizontal => pos.y > bar_rect.bottom(),
                };
                if on_labels {
                    return response.on_hover_text_at_pointer(if near_max { hi } else { lo });
                }
            }
        }
        response
    }

    /// Paint into an explicit rect with an explicit foreground color. Split out
    /// from [`Self::ui`] so callers that own a painter (e.g. chrome) can reuse
    /// the drawing without re-allocating.
    pub fn paint(&self, painter: &egui::Painter, rect: Rect, fg: Color32) {
        let stroke = Stroke::new(1.0_f32, fg);
        // Reserve the legend strip first; the bar + ticks fill what remains.
        let (bar_area, legend_area) = self.split_legend(rect);
        let bar_rect = self.bar_rect(bar_area);

        let gradient_rect = self.gradient_rect(bar_rect);
        // No colormap: the Disabled WindowText pen and no gradient.
        let stroke = if self.colormap.is_some() {
            self.paint_gradient(painter, bar_rect, gradient_rect);
            stroke
        } else {
            Stroke::new(1.0_f32, fg.gamma_multiply(0.4))
        };
        painter.rect_stroke(
            gradient_rect,
            egui::CornerRadius::ZERO,
            stroke,
            egui::StrokeKind::Inside,
        );

        self.paint_ticks_and_labels(painter, bar_rect, fg);
        self.paint_end_labels(painter, bar_rect, fg);
        if let Some(legend_area) = legend_area {
            self.paint_legend(painter, legend_area, fg);
        }
    }

    /// The bar's "long" pixel extent (height when vertical, width when
    /// horizontal): the axis along which the value range is mapped.
    fn bar_length(&self, bar_rect: Rect) -> f32 {
        match self.orientation {
            ColorBarOrientation::Vertical => bar_rect.height(),
            ColorBarOrientation::Horizontal => bar_rect.width(),
        }
    }

    /// Carve the legend strip off `rect`, returning `(remaining, legend_rect)`.
    /// The legend sits at the far end of the cross axis (to the right of the
    /// ticks when vertical, below them when horizontal). `None` when no legend.
    fn split_legend(&self, rect: Rect) -> (Rect, Option<Rect>) {
        if self.legend.is_empty() {
            return (rect, None);
        }
        // A single line of text rotated to run along the bar: reserve its line
        // height across the cross axis (silx `_VerticalLegend` fixes its width
        // to the font height).
        match self.orientation {
            ColorBarOrientation::Vertical => {
                let split = rect.right() - LEGEND_WIDTH;
                (
                    Rect::from_min_max(rect.min, pos2(split - LEGEND_GAP, rect.bottom())),
                    Some(Rect::from_min_max(pos2(split, rect.top()), rect.max)),
                )
            }
            ColorBarOrientation::Horizontal => {
                let split = rect.bottom() - (TICK_FONT_SIZE + 6.0);
                (
                    Rect::from_min_max(rect.min, pos2(rect.right(), split)),
                    Some(Rect::from_min_max(pos2(rect.left(), split), rect.max)),
                )
            }
        }
    }

    /// The gradient strip rect inside `area`: a fixed-thickness band, leaving
    /// the rest of the cross axis for ticks/labels (to its left when vertical,
    /// below it when horizontal).
    fn bar_rect(&self, area: Rect) -> Rect {
        let thickness = BAR_THICKNESS.min(match self.orientation {
            ColorBarOrientation::Vertical => area.width(),
            ColorBarOrientation::Horizontal => area.height(),
        });
        match self.orientation {
            // silx `ColorScaleBar`: the colorscale is the right column, the
            // tick bar sits to its left, the end labels in the rows above and
            // below.
            ColorBarOrientation::Vertical => {
                let row = if self.min_max_visible {
                    END_LABEL_HEIGHT
                } else {
                    0.0
                };
                Rect::from_min_max(
                    pos2(area.right() - thickness, area.top() + row),
                    pos2(area.right(), area.bottom() - row),
                )
            }
            ColorBarOrientation::Horizontal => {
                Rect::from_min_max(area.min, pos2(area.right(), area.top() + thickness))
            }
        }
    }

    /// The gradient rect inside `bar_rect`: inset by [`TEXT_MARGIN`] at both
    /// ends of the value axis. silx `_ColorScale.paintEvent` draws
    /// `QRect(0, margin, w - 1, h - 2*margin - 1)` with a 1 px pen, which
    /// covers its far edge too, so the outline ends on the inset.
    fn gradient_rect(&self, bar_rect: Rect) -> Rect {
        let lead = TEXT_MARGIN;
        let trail = TEXT_MARGIN;
        match self.orientation {
            ColorBarOrientation::Vertical => Rect::from_min_max(
                pos2(bar_rect.left(), bar_rect.top() + lead),
                pos2(bar_rect.right(), bar_rect.bottom() - trail),
            ),
            ColorBarOrientation::Horizontal => Rect::from_min_max(
                pos2(bar_rect.left() + lead, bar_rect.top()),
                pos2(bar_rect.right() - trail, bar_rect.bottom()),
            ),
        }
    }

    /// Pixel position along the bar for normalized fraction `frac` in `[0, 1]`
    /// (0 at `vmin`, 1 at `vmax`): top→bottom when vertical (`vmax` on top),
    /// left→right when horizontal.
    fn pos_for_frac(&self, bar_rect: Rect, frac: f32) -> f32 {
        match self.orientation {
            // silx `_TickBar._getRelativePosition` returns `1 - frac`, then
            // `height * relPos`: frac=1 (vmax) -> top, frac=0 (vmin) -> bottom.
            ColorBarOrientation::Vertical => bar_rect.top() + tick_offset(bar_rect.height(), frac),
            ColorBarOrientation::Horizontal => {
                bar_rect.left() + tick_offset(bar_rect.width(), 1.0 - frac)
            }
        }
    }

    /// Fill `strip` with the colormap gradient (silx `_ColorScale`): a linear
    /// gradient with `_NB_CONTROL_POINTS = 256` stops stretched over the whole
    /// `bar_rect` (`QGradient.StretchToDeviceMode`) and shown through `strip`,
    /// so colours blend smoothly between control points.
    fn paint_gradient(&self, painter: &egui::Painter, bar_rect: Rect, strip: Rect) {
        let Some(colormap) = &self.colormap else {
            return;
        };
        let along = |r: Rect| match self.orientation {
            ColorBarOrientation::Vertical => (r.top(), r.bottom()),
            ColorBarOrientation::Horizontal => (r.left(), r.right()),
        };
        let (bar_lo, bar_hi) = along(bar_rect);
        let (lo, hi) = along(strip);
        // Stop position `t` (0 = vmin end) -> coordinate along the axis.
        let coord = |t: f32| match self.orientation {
            ColorBarOrientation::Vertical => bar_hi - t * (bar_hi - bar_lo),
            ColorBarOrientation::Horizontal => bar_lo + t * (bar_hi - bar_lo),
        };
        let t_at = |c: f32| match self.orientation {
            ColorBarOrientation::Vertical => (bar_hi - c) / (bar_hi - bar_lo),
            ColorBarOrientation::Horizontal => (c - bar_lo) / (bar_hi - bar_lo),
        };
        let last = (NB_CONTROL_POINTS - 1) as f32;
        let color_at = |t: f32| {
            let x = (t * last).clamp(0.0, last);
            let (i, f) = (x.floor() as usize, x.fract());
            let a = colormap.sample(i, NB_CONTROL_POINTS);
            let b = colormap.sample((i + 1).min(NB_CONTROL_POINTS - 1), NB_CONTROL_POINTS);
            let mix = |k: usize| (f32::from(a[k]) * (1.0 - f) + f32::from(b[k]) * f).round() as u8;
            Color32::from_rgb(mix(0), mix(1), mix(2))
        };
        // Cut positions: both edges of the strip and every control point
        // between them, in increasing coordinate.
        let mut cuts = vec![lo];
        let mut stops: Vec<f32> = (0..NB_CONTROL_POINTS)
            .map(|i| coord(i as f32 / last))
            .filter(|&c| c > lo && c < hi)
            .collect();
        stops.sort_by(f32::total_cmp);
        cuts.extend(stops);
        cuts.push(hi);
        let mut mesh = egui::Mesh::default();
        for c in cuts {
            let color = color_at(t_at(c));
            match self.orientation {
                ColorBarOrientation::Vertical => {
                    mesh.colored_vertex(pos2(strip.left(), c), color);
                    mesh.colored_vertex(pos2(strip.right(), c), color);
                }
                ColorBarOrientation::Horizontal => {
                    mesh.colored_vertex(pos2(c, strip.top()), color);
                    mesh.colored_vertex(pos2(c, strip.bottom()), color);
                }
            }
            let n = mesh.vertices.len() as u32;
            if n >= 4 {
                mesh.add_triangle(n - 4, n - 3, n - 2);
                mesh.add_triangle(n - 3, n - 1, n - 2);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }

    /// Draw major ticks (with labels) and minor sub-ticks along the bar.
    fn paint_ticks_and_labels(&self, painter: &egui::Painter, bar_rect: Rect, fg: Color32) {
        let Some(colormap) = &self.colormap else {
            return;
        };
        if colormap.vmax <= colormap.vmin {
            return;
        }
        let length = self.bar_length(bar_rect) as f64;
        let nticks = self.nb_ticks(length);
        let font = app_font(painter.ctx(), TICK_FONT_SIZE);
        let Some(layout) = self.tick_layout(nticks, &|text: &str| {
            painter
                .layout_no_wrap(text.to_owned(), font.clone(), fg)
                .size()
                .x
        }) else {
            return;
        };
        let stroke = Stroke::new(1.0_f32, fg);
        // silx paints the `_TickBar` in its own widget; keep it off the end labels.
        let painter =
            &painter.with_clip_rect(painter.clip_rect().intersect(match self.orientation {
                ColorBarOrientation::Vertical => Rect::from_min_max(
                    pos2(bar_rect.left() - WIDTH_DISP_VAL, bar_rect.top()),
                    pos2(bar_rect.left(), bar_rect.bottom()),
                ),
                ColorBarOrientation::Horizontal => {
                    Rect::from_x_y_ranges(bar_rect.x_range(), f32::NEG_INFINITY..=f32::INFINITY)
                }
            }));

        for &v in &layout.sub_ticks {
            self.paint_tick(painter, bar_rect, v, None, stroke, &font, fg);
        }
        for &v in &layout.ticks {
            let label = layout.format.format(v);
            self.paint_tick(painter, bar_rect, v, Some(label), stroke, &font, fg);
        }
    }

    /// Paint a single tick mark at value `v`; major ticks (with `label`) draw
    /// the full line and the text, minor sub-ticks a half-length line only
    /// (silx `_TickBar._paintTick`).
    #[allow(clippy::too_many_arguments)]
    fn paint_tick(
        &self,
        painter: &egui::Painter,
        bar_rect: Rect,
        v: f64,
        label: Option<String>,
        stroke: Stroke,
        font: &FontId,
        fg: Color32,
    ) {
        // silx shows no tick whose value lies outside the colormap range (the
        // reference render has no `0.0` tick under a bar starting at 0.0183).
        let Some(colormap) = &self.colormap else {
            return;
        };
        let frac = tick_frac(colormap, v);
        if !(0.0..=1.0).contains(&frac) {
            return;
        }
        let line_width = if label.is_some() {
            LINE_WIDTH
        } else {
            LINE_WIDTH / 2.0
        };
        match self.orientation {
            ColorBarOrientation::Vertical => {
                let y = self.pos_for_frac(bar_rect, frac);
                painter.line_segment(
                    [
                        pos2(bar_rect.left() - line_width, y),
                        pos2(bar_rect.left(), y),
                    ],
                    stroke,
                );
                if let Some(label) = label {
                    // silx `_paintTick`: the baseline sits at `int(tick + fm.height() / 2)`;
                    // egui's galley top is that baseline less the glyph offset. The
                    // 5 px tick margin keeps the end labels inside the bar span.
                    let galley = painter.layout_no_wrap(label, font.clone(), fg);
                    let baseline =
                        (y + crate::widget::qt_font_metrics::height(painter.ctx(), font) / 2.0)
                            .floor();
                    painter.galley(
                        pos2(
                            bar_rect.left() - WIDTH_DISP_VAL,
                            baseline - galley.rows[0].glyphs[0].pos.y,
                        ),
                        galley,
                        fg,
                    );
                }
            }
            ColorBarOrientation::Horizontal => {
                let x = self.pos_for_frac(bar_rect, frac);
                painter.line_segment(
                    [
                        pos2(x, bar_rect.bottom() - line_width),
                        pos2(x, bar_rect.bottom()),
                    ],
                    stroke,
                );
                if let Some(label) = label {
                    // Same edge-overhang guard on the horizontal (x) axis.
                    let galley = painter.layout_no_wrap(label, font.clone(), fg);
                    let half_w = galley.size().x * 0.5;
                    let cx = crate::widget::chrome::clamp_label_center(
                        x,
                        bar_rect.left(),
                        bar_rect.right(),
                        half_w,
                    );
                    painter.galley(
                        pos2(cx - half_w, bar_rect.bottom() + TICK_LABEL_GAP),
                        galley,
                        fg,
                    );
                }
            }
        }
    }

    /// Draw the formatted `vmin`/`vmax` labels at the bar ends (silx
    /// `ColorScaleBar._updateMinMax`).
    fn paint_end_labels(&self, painter: &egui::Painter, bar_rect: Rect, fg: Color32) {
        let font = label_font(painter.ctx());
        let Some((min_text, max_text)) = self.end_label_texts() else {
            return;
        };
        // A `QLabel` is `text_width` wide and draws its text from its left edge,
        // so a right-aligned one starts `text_width` before the right edge.
        let at_right = |x: f32, y: f32, align: Align2, text: String| {
            let width = crate::widget::qt_font_metrics::text_width(painter.ctx(), &font, &text);
            painter.text(pos2(x - width, y), align, text, font.clone(), fg);
        };
        match self.orientation {
            ColorBarOrientation::Vertical => {
                // Right-aligned in their own rows (silx `AlignRight`), each a
                // `QLabel` box flush with the bar (grid spacing 0): the max
                // label's ends at the top, the min label's starts at the bottom.
                let shift = crate::widget::qt_font_metrics::galley_shift(painter.ctx(), &font);
                let line = crate::widget::qt_font_metrics::height(painter.ctx(), &font);
                at_right(
                    bar_rect.right(),
                    bar_rect.top() - line + shift,
                    Align2::LEFT_TOP,
                    max_text,
                );
                at_right(
                    bar_rect.right(),
                    bar_rect.bottom() + shift,
                    Align2::LEFT_TOP,
                    min_text,
                );
            }
            ColorBarOrientation::Horizontal => {
                painter.text(
                    pos2(bar_rect.left(), bar_rect.bottom() + TICK_LABEL_GAP),
                    Align2::LEFT_TOP,
                    min_text,
                    font.clone(),
                    fg,
                );
                at_right(
                    bar_rect.right(),
                    bar_rect.bottom() + TICK_LABEL_GAP,
                    Align2::LEFT_TOP,
                    max_text,
                );
            }
        }
    }

    /// Draw the legend text rotated to run along the bar (silx
    /// `_VerticalLegend`: rotated 270° for the vertical layout).
    fn paint_legend(&self, painter: &egui::Painter, area: Rect, fg: Color32) {
        let font = label_font(painter.ctx());
        let galley = painter.layout_no_wrap(self.legend.clone(), font, fg);
        match self.orientation {
            ColorBarOrientation::Vertical => {
                // Rotated 270° (silx painter.rotate(270)): text reads bottom-up,
                // centered along the bar. egui rotation is clockwise-positive, so
                // -90° gives the silx orientation.
                //
                // epaint's `with_angle_and_anchor` with `CENTER_CENTER` lands the
                // galley center at `pos + galley_center` (the rotation term cancels,
                // so the offset is angle-independent), NOT at `pos`. Pre-subtracting
                // the galley center cancels that offset so the legend's visual center
                // sits on the strip center regardless of legend length — the same
                // idiom as `chrome::draw_rotated_label`.
                let angle = -std::f32::consts::FRAC_PI_2;
                let pos = area.center() - galley.rect.center().to_vec2();
                painter.add(egui::Shape::Text(
                    egui::epaint::TextShape::new(pos, galley, fg)
                        .with_angle_and_anchor(angle, Align2::CENTER_CENTER),
                ));
            }
            ColorBarOrientation::Horizontal => {
                let center = area.center();
                let pos = center - galley.size() * 0.5;
                painter.add(egui::epaint::TextShape::new(pos, galley, fg));
            }
        }
    }

    /// Compute the tick values, sub-ticks, and label format for the current
    /// range under the colormap's normalization (silx `_TickBar.computeTicks`).
    fn tick_layout(&self, nticks: usize, measure: &dyn Fn(&str) -> f32) -> Option<TickLayout> {
        let cm = self.colormap.as_ref()?;
        Some(tick_layout_with(
            cm.vmin,
            cm.vmax,
            cm.normalization,
            nticks,
            self.display_type,
            measure,
        ))
    }
}

/// Pixel offset from the start of a bar `length` px long for a tick at `frac`
/// (0 = `vmin`, 1 = `vmax`, `vmax` first): silx `_TickBar._paintTick`,
/// `int((length - 2*margin - 1) * (1 - frac) + margin)`.
fn tick_offset(length: f32, frac: f32) -> f32 {
    ((length - 2.0 * TEXT_MARGIN - 1.0) * (1.0 - frac) + TEXT_MARGIN).trunc()
}

/// silx `_TickBar._getOptimalNbTicks`: `max(2, round(density * length))`.
fn optimal_nb_ticks(length: f64, density: f64) -> usize {
    2.0_f64.max((density * length).round_ties_even()) as usize
}

/// The UNCLAMPED bar fraction for a tick value — silx
/// `_TickBar._getRelativePosition` (ColorBar.py:808-820), `1 - relativePos`
/// in rsplot's frac convention (0 at `vmin`, 1 at `vmax`).
///
/// Distinct by design from [`Colormap::normalize`], the shader mirror that
/// clamps into `[0, 1]` for color lookup: a tick outside `[vmin, vmax]` (the
/// nice-number `graphmin`/`graphmax`, or a log decade below `vmin`) must
/// extrapolate past the bar and be clipped by the widget viewport, not land on
/// the bar edge labeled with a value that is not the edge value.
///
/// Ported quirks: silx returns relative position `0.0` — the `vmax` end, frac
/// `1.0` here — when the normalized value is non-finite (:818-819; a log tick
/// at `v <= 0`, or a gamma tick below `vmin` whose negative ratio powers to
/// NaN). A degenerate or log-invalid *range* has `one_over_range == 0`
/// (`Colormap::norm_bounds`), collapsing every tick to frac `0` — silx has no
/// defined behavior there (its arithmetic yields NaN heights), and
/// `paint_ticks_and_labels` never reaches this path for `vmax <= vmin`.
fn tick_frac(colormap: &Colormap, v: f64) -> f32 {
    let (cmap_min, one_over_range) = colormap.norm_bounds();
    let base = one_over_range * (colormap.normalization.transform(v) as f32 - cmap_min);
    let frac = match colormap.normalization {
        Normalization::Gamma => base.powf(colormap.gamma),
        _ => base,
    };
    if frac.is_finite() { frac } else { 1.0 }
}

// --- Tick layout (pure) ------------------------------------------------------

/// The label-format chosen for a tick set (silx `_TickBar._getFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TickFormat {
    /// Standard fixed-point with `nfrac` fractional digits (`{:.nfrac}f`).
    Standard(usize),
    /// Scientific with no fractional digits (`{:.0e}`).
    Scientific,
}

impl TickFormat {
    /// Format a tick value (silx `self.form.format(val)`).
    fn format(self, v: f64) -> String {
        match self {
            TickFormat::Standard(nfrac) => format!("{v:.nfrac$}"),
            // silx `{0:.0e}` -> mantissa with no decimals plus exponent.
            TickFormat::Scientific => python_exp(v, 0),
        }
    }
}

/// The result of laying out ticks for one range: major tick values, minor
/// sub-tick values, and the chosen label format (silx `_TickBar` state).
#[derive(Clone, Debug, PartialEq)]
struct TickLayout {
    ticks: Vec<f64>,
    sub_ticks: Vec<f64>,
    format: TickFormat,
}

/// Lay out ticks for `[vmin, vmax]` under `norm` requesting `nticks` ticks
/// (silx `_TickBar.computeTicks`). Log normalization uses decade layout, every
/// other normalization (linear/sqrt/gamma/arcsinh) falls back to linear nice
/// numbers, matching silx where only `LogarithmicNormalization` branches.
#[cfg(test)]
fn tick_layout(vmin: f64, vmax: f64, norm: Normalization, nticks: usize) -> TickLayout {
    tick_layout_with(vmin, vmax, norm, nticks, None, &|s: &str| {
        s.len() as f32 * 6.0
    })
}

/// [`tick_layout`] with a forced label format (silx `_getFormat`).
fn tick_layout_with(
    vmin: f64,
    vmax: f64,
    norm: Normalization,
    nticks: usize,
    forced: Option<TickDisplay>,
    measure: &dyn Fn(&str) -> f32,
) -> TickLayout {
    if vmin == vmax {
        // No range: no ticks (silx returns empty tuples).
        return TickLayout {
            ticks: Vec::new(),
            sub_ticks: Vec::new(),
            format: TickFormat::Standard(0),
        };
    }
    let (ticks, sub_ticks, nfrac) = match norm {
        Normalization::Log => compute_ticks_log(vmin, vmax, nticks),
        _ => {
            let (ticks, nfrac) = compute_ticks_lin(vmin, vmax, nticks);
            (ticks, Vec::new(), nfrac)
        }
    };
    let format = match forced {
        None => guess_format(&ticks, nfrac, measure),
        Some(TickDisplay::Standard) => TickFormat::Standard(nfrac),
        Some(TickDisplay::Scientific) => TickFormat::Scientific,
    };
    TickLayout {
        ticks,
        sub_ticks,
        format,
    }
}

/// silx `_TickBar._computeTicksLin` via `ticklayout.niceNumbers`: tick values
/// from `arange(graphmin, graphmax, spacing)` and the fractional-digit count.
fn compute_ticks_lin(vmin: f64, vmax: f64, nticks: usize) -> (Vec<f64>, usize) {
    let (graphmin, graphmax, spacing, nfrac) = nice_numbers(vmin, vmax, nticks);
    (arange(graphmin, graphmax, spacing), nfrac)
}

/// silx `_TickBar._computeTicksLog`: decade ticks `10^arange(low, high, spacing)`
/// and, when `spacing == 1`, the 2..10 sub-ticks per decade
/// (`ticklayout.computeLogSubTicks`).
fn compute_ticks_log(vmin: f64, vmax: f64, nticks: usize) -> (Vec<f64>, Vec<f64>, usize) {
    let log_min = vmin.log10();
    let log_max = vmax.log10();
    let (low, high, spacing, nfrac) = nice_numbers_for_log10(log_min, log_max, nticks);
    let exps = arange(low as f64, high as f64, spacing as f64);
    let ticks: Vec<f64> = exps.iter().map(|&e| 10f64.powf(e)).collect();
    let sub_ticks = if spacing == 1 {
        compute_log_sub_ticks(&ticks, 10f64.powi(low), 10f64.powi(high))
    } else {
        Vec::new()
    };
    (ticks, sub_ticks, nfrac)
}

/// silx `_TickBar._guessType`: keep the standard fixed-point format unless the
/// widest standard label is wider than `_WIDTH_DISP_VAL - _LINE_WIDTH` pixels,
/// in which case use scientific. `measure` is the rendered width of a label.
fn guess_format(ticks: &[f64], nfrac: usize, measure: &dyn Fn(&str) -> f32) -> TickFormat {
    let standard = TickFormat::Standard(nfrac);
    let widest = ticks
        .iter()
        .map(|&t| measure(&standard.format(t)))
        .fold(0.0_f32, f32::max);
    if widest > WIDTH_DISP_VAL - LINE_WIDTH {
        TickFormat::Scientific
    } else {
        standard
    }
}

// --- ticklayout.py ports (pure) ----------------------------------------------
//
// The linear nice-number core (`number_of_digits`, `nice_num`, `nice_numbers`)
// lives in `crate::core::ticklayout`; only the log10 decade layout below is
// colorbar-specific.

/// silx `ticklayout.niceNumbersForLog10`: integer decade layout `(low, high,
/// spacing, nfrac)` in log10 space.
fn nice_numbers_for_log10(min_log: f64, max_log: f64, nticks: usize) -> (i32, i32, i32, usize) {
    let mut graphminlog = min_log.floor();
    let mut graphmaxlog = max_log.ceil();
    let rangelog = graphmaxlog - graphminlog;

    let spacing;
    if rangelog <= nticks as f64 {
        spacing = 1.0;
    } else {
        spacing = (rangelog / nticks as f64).floor();
        graphminlog = (graphminlog / spacing).floor() * spacing;
        graphmaxlog = (graphmaxlog / spacing).ceil() * spacing;
    }
    let nfrac = number_of_digits(spacing);
    (
        graphminlog as i32,
        graphmaxlog as i32,
        spacing as i32,
        nfrac,
    )
}

/// silx `ticklayout.computeLogSubTicks`: the 2..10 minor ticks within
/// `[low_bound, high_bound]` for each decade in `ticks`.
fn compute_log_sub_ticks(ticks: &[f64], low_bound: f64, high_bound: f64) -> Vec<f64> {
    if ticks.is_empty() {
        return Vec::new();
    }
    let mut res = Vec::new();
    for &orig in ticks {
        for index in 2..10 {
            let data_pos = orig * index as f64;
            if low_bound <= data_pos && data_pos <= high_bound {
                res.push(data_pos);
            }
        }
    }
    res
}

/// numpy `arange(start, stop, step)`: values `start, start+step, …` strictly
/// below `stop` (the stop is exclusive). silx ticks are produced this way, so
/// `graphmax` itself is not emitted.
fn arange(start: f64, stop: f64, step: f64) -> Vec<f64> {
    let mut out = Vec::new();
    if step <= 0.0 {
        return out;
    }
    // Mirror numpy's count: ceil((stop - start) / step) elements.
    let n = ((stop - start) / step).ceil();
    if !n.is_finite() || n <= 0.0 {
        return out;
    }
    let n = n as i64;
    // numpy fills from the first two values: delta = (start + step) - start.
    let delta = (start + step) - start;
    for i in 0..n {
        out.push(start + i as f64 * delta);
    }
    out
}

/// Python `"%.{prec}e"` / `"{:.{prec}e}"`: the exponent carries a sign and at
/// least two digits (Rust prints `1e4`, Python `1e+04`).
fn python_exp(v: f64, prec: usize) -> String {
    if v.is_nan() {
        return "nan".to_owned();
    }
    let s = format!("{v:.prec$e}");
    let Some((mantissa, exp)) = s.split_once('e') else {
        return s;
    };
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', exp),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

/// silx `ColorScaleBar._updateMinMax` end-label format: `%.7g` when the value is
/// 0 or `0 <= log10(abs(v)) < 7`, else `%.2e`. Shared with
/// [`crate::widget::histogram_colorbar`] for its end/handle value labels.
///
/// The `%.7g` branch routes through the single `%g` owner,
/// [`crate::widget::stats_widget::format_significant`], so the fixed-vs-
/// exponential decision is made on the post-rounding exponent (R2-25): a value
/// that carries up across a decade inside the `< 7` gate (`9999999.9`) formats
/// like silx `"%.7g"` (`1e+07`), not `10000000`.
pub(crate) fn format_end_label(v: f64) -> String {
    if v == 0.0 {
        return crate::widget::stats_widget::format_significant(0.0, 7);
    }
    let log = v.abs().log10();
    if (0.0..7.0).contains(&log) {
        crate::widget::stats_widget::format_significant(v, 7)
    } else {
        python_exp(v, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::colormap::Colormap;
    use crate::test_util::HeadlessRun;

    // --- tick clipping (silx paints the _TickBar inside its own widget) ----

    #[test]
    fn a_tick_outside_the_range_is_not_drawn() {
        // 0.0183..1.0 has a nice tick at 0.0, past the bar's end: its line
        // falls below the tick bar and silx's clipping leaves nothing visible.
        let w = ColorBarWidget::new(Colormap::viridis(0.0183, 1.0));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(70.0, 300.0));
        let bar = w.bar_rect(rect);
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.paint(ui.painter(), rect, Color32::BLACK);
        });
        let mut checked = 0;
        for s in &out.shapes {
            let egui::Shape::Text(t) = &s.shape else {
                continue;
            };
            if t.galley.text().contains('.') && t.galley.text().len() <= 4 {
                checked += 1;
                assert_ne!(t.galley.text(), "0.0", "tick below vmin was drawn");
            }
        }
        assert!(checked > 0, "no tick labels painted");
        for s in &out.shapes {
            if let egui::Shape::LineSegment { points, .. } = &s.shape {
                assert!(points[0].y <= bar.bottom(), "tick line below the bar");
            }
        }
    }

    #[test]
    fn end_labels_are_placed_by_their_qlabel_text_width() {
        // A `QLabel` right-aligned in its cell is `QFontMetrics::boundingRect`
        // wide and draws its text from its left edge.
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        let mut out = None;
        let mut widths = std::collections::HashMap::new();
        for _ in 0..3 {
            out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                w.show_column(ui, column);
                let font = label_font(ui.ctx());
                for text in ["0", "1"] {
                    let width = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
                    widths.insert(text, width);
                }
            }));
        }
        let inner = column.shrink(COLORBAR_MARGIN);
        let bar = w.bar_rect(inner);
        let mut checked = 0;
        for s in out.unwrap().shapes {
            let egui::Shape::Text(t) = &s.shape else {
                continue;
            };
            let text = t.galley.text();
            if text != "0" && text != "1" {
                continue;
            }
            assert_eq!(t.pos.x, bar.right() - widths[text], "{text:?}");
            checked += 1;
        }
        assert_eq!(checked, 2);
    }

    /// silx `ColorScaleBar` rows 0 and 2 hold the `QLabel`s flush against the
    /// scale widget (grid spacing 0): the max label's box ends at the bar's top
    /// and the min label's starts at its bottom, and Qt puts a label's
    /// baseline `ascent` below its box top (qlabel.cpp, `QStyle::drawItemText`).
    #[test]
    fn end_label_baselines_follow_qts_ascent_and_descent() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        let mut out = None;
        let mut qt = (0.0, 0.0);
        for _ in 0..3 {
            out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                w.show_column(ui, column);
                qt = crate::widget::qt_font_metrics::font_metrics(ui.ctx(), &label_font(ui.ctx()));
            }));
        }
        let bar = w.bar_rect(column.shrink(COLORBAR_MARGIN));
        let baseline = |text: &str| {
            out.as_ref()
                .unwrap()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        Some(t.pos.y + t.galley.rows[0].glyphs[0].pos.y)
                    }
                    _ => None,
                })
        };
        assert_eq!(baseline("1"), Some(bar.top() - qt.1), "max label");
        assert_eq!(baseline("0"), Some(bar.bottom() + qt.0), "min label");
    }

    #[test]
    fn labels_and_marks_are_black_with_silx_font_sizes() {
        // silx: `WindowText` pen (black); tick labels `_FONT_SIZE` = 10 px,
        // end labels and legend the application font of the `QLabel`s (the
        // Body text style, 9 pt = 12 px in the Fusion capture).
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0)).with_legend("Legend");
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show_column(ui, column);
        });
        let (mut ticks, mut ends) = (0, 0);
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Text(t) => {
                    let f = &t.galley.job.sections[0].format;
                    assert_eq!(f.color, Color32::BLACK, "{:?}", t.galley.text());
                    let text = t.galley.text();
                    if text.contains('.') && text.len() <= 4 {
                        ticks += 1;
                        assert_eq!(f.font_id.size, TICK_FONT_SIZE, "{text:?}");
                    } else {
                        ends += 1;
                        assert_eq!(
                            f.font_id.size,
                            ctx.global_style().text_styles[&egui::TextStyle::Body].size,
                            "{text:?}"
                        );
                    }
                }
                egui::Shape::LineSegment { stroke, .. } => {
                    assert_eq!(stroke.color, Color32::BLACK)
                }
                egui::Shape::Rect(r) if r.fill == Color32::TRANSPARENT => {
                    assert_eq!(r.stroke.color, Color32::BLACK)
                }
                _ => {}
            }
        }
        assert!(ticks > 0 && ends > 0);
    }

    /// `QLabel` end labels, the `_TickBar` labels (`QFont()` at 10 px) and the
    /// legend all use the application font, not the plot (DejaVu) font.
    #[test]
    fn labels_use_the_application_font() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0)).with_legend("Legend");
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        // The plot font registers on the first pass and is used from the next.
        let mut out = None;
        for _ in 0..3 {
            out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                w.show_column(ui, column);
            }));
        }
        let mut texts = 0;
        for s in &out.unwrap().shapes {
            if let egui::Shape::Text(t) = &s.shape {
                texts += 1;
                let f = &t.galley.job.sections[0].format.font_id;
                assert_eq!(
                    f.family,
                    egui::FontFamily::Proportional,
                    "{:?}",
                    t.galley.text()
                );
            }
        }
        assert!(texts > 0);
    }

    #[test]
    fn vertical_tick_label_baseline_is_the_tick_plus_half_the_font_height() {
        // `_TickBar._paintTick`: drawText(QPoint(0, int(height + fm.height() / 2))).
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        let mut out = None;
        for _ in 0..3 {
            out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                w.show_column(ui, column);
            }));
        }
        let fm_height =
            crate::widget::qt_font_metrics::height(&ctx, &app_font(&ctx, TICK_FONT_SIZE));
        let shapes: Vec<_> = out.unwrap().shapes.into_iter().map(|s| s.shape).collect();
        let bar = w.bar_rect(column);
        let mut checked = 0;
        for shape in &shapes {
            let egui::Shape::LineSegment { points, .. } = shape else {
                continue;
            };
            let y = points[0].y;
            let is_major = (points[1].x - points[0].x - LINE_WIDTH).abs() < 1e-3;
            if !is_major {
                continue;
            }
            let baseline = (y + fm_height / 2.0).floor();
            let found = shapes.iter().any(|s| match s {
                egui::Shape::Text(t) => {
                    t.pos.x < points[0].x
                        && (t.pos.y + t.galley.rows[0].glyphs[0].pos.y - baseline).abs() < 1e-3
                }
                _ => false,
            });
            assert!(
                found,
                "no label with baseline {baseline} for the tick at {y}"
            );
            checked += 1;
        }
        for shape in &shapes {
            if let egui::Shape::Text(t) = shape
                && t.pos.x < bar.left()
            {
                let r = t.visual_bounding_rect();
                assert!(
                    r.top() >= bar.top() && r.bottom() <= bar.bottom(),
                    "{r:?} {bar:?}"
                );
            }
        }
        assert!(checked >= 5, "{checked} ticks");
    }

    /// Window-relative outline of the gradient when the colorbar fills silx's
    /// 88x464 `ColorBarWidget` column (qtgeom/plot2d_image.txt).
    fn qt_column_outline() -> Rect {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(88.0, 464.0));
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show_column(ui, column);
        });
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == Color32::TRANSPARENT => Some(r.rect),
                _ => None,
            })
            .expect("no gradient outline")
    }

    #[test]
    fn the_column_keeps_qts_nine_pixel_margin_on_the_scale_side() {
        // ColorBarWidget x=612 w=88, layout margins 9: _ColorScale x=666 w=25
        // ends at 691 = 700 - 9.
        let r = qt_column_outline();
        assert_eq!((r.left(), r.right()), (54.0, 79.0));
    }

    #[test]
    fn the_scale_starts_below_the_end_label_row() {
        // ColorBarWidget y=39 h=464, margins 9; _ColorScale y=65 h=412 (a 17 px
        // label row above and below); drawRect(0, 5, w-1, h-11) with a 1 px pen
        // covers rows 70..=471 (the capture's last black row), so the outline
        // rect ends at 472.
        let r = qt_column_outline();
        assert_eq!((r.top(), r.bottom()), (70.0 - 39.0, 472.0 - 39.0));
    }

    #[test]
    fn the_side_column_is_painted_white() {
        // silx's colorbar column is white, not the host panel colour.
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let column = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(COLORBAR_WIDTH, 300.0));
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show_column(ui, column);
        });
        let covers = out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => r.fill == Color32::WHITE && r.rect.contains_rect(column),
            _ => false,
        });
        assert!(covers, "no white rect covering the column");
    }

    #[test]
    fn the_gradient_is_one_smooth_mesh_not_bands() {
        // silx `_ColorScale`: a 256-stop QLinearGradient, interpolated between stops.
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(70.0, 300.0));
        let gradient = w.gradient_rect(w.bar_rect(rect));
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.paint(ui.painter(), rect, Color32::BLACK);
        });
        let bands = out
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill != Color32::TRANSPARENT))
            .count();
        assert_eq!(bands, 0, "filled strips are stepped bands");
        let mesh = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) => Some(m.clone()),
                _ => None,
            })
            .expect("gradient mesh");
        let ys: Vec<f32> = mesh.vertices.iter().map(|v| v.pos.y).collect();
        let lo = ys.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert_eq!((lo, hi), (gradient.top(), gradient.bottom()));
        // One vertex pair per control point inside the strip, plus its edges.
        assert!(mesh.vertices.len() >= 2 * 240, "{}", mesh.vertices.len());
    }

    // --- tick_frac (silx _TickBar._getRelativePosition) -------------------

    #[test]
    fn tick_frac_is_unclamped_outside_the_range() {
        // silx `_getRelativePosition` does not clamp (ColorBar.py:808-820):
        // graphmin below vmin extrapolates past the bar (negative frac) and
        // graphmax above vmax past the far end (frac > 1) — unlike the
        // shader-mirror Colormap::normalize, which clamps both.
        let cm = Colormap::viridis(0.13, 0.87);
        assert!(tick_frac(&cm, 0.0) < 0.0, "graphmin tick must extrapolate");
        assert!(tick_frac(&cm, 1.0) > 1.0, "graphmax tick must extrapolate");
        assert_eq!(cm.normalize(0.0), 0.0, "the shader mirror still clamps");
        assert_eq!(cm.normalize(1.0), 1.0);
        // In-range values agree with the shader mirror.
        let mid = f64::from(cm.normalize(0.5));
        assert!((f64::from(tick_frac(&cm, 0.5)) - mid).abs() < 1e-6);
    }

    #[test]
    fn tick_frac_log_decade_below_vmin_extrapolates() {
        // The R2-13 impact case: a log bar with vmin = 3 must NOT show the
        // decade tick "1" at 3's position — it extrapolates below the bar.
        let cm = Colormap::viridis(3.0, 300.0).with_normalization(Normalization::Log);
        assert!(tick_frac(&cm, 1.0) < 0.0);
        assert_eq!(cm.normalize(1.0), 0.0, "the shader mirror still clamps");
    }

    #[test]
    fn tick_frac_non_finite_norm_lands_at_the_vmax_end() {
        // silx returns relative position 0.0 — the vmax end — for a
        // non-finite normalized value (ColorBar.py:818-819).
        let log = Colormap::viridis(1.0, 100.0).with_normalization(Normalization::Log);
        assert_eq!(tick_frac(&log, 0.0), 1.0); // log10(0) = -inf
        assert_eq!(tick_frac(&log, -5.0), 1.0); // log10(neg) = NaN
        // Gamma below vmin: negative ratio to a fractional power is NaN.
        let gamma = Colormap::viridis(0.0, 1.0)
            .with_normalization(Normalization::Gamma)
            .with_gamma(0.5);
        assert_eq!(tick_frac(&gamma, -1.0), 1.0);
    }

    // The linear `number_of_digits` / `nice_num` / `nice_numbers` core is
    // tested in `crate::core::ticklayout`; only the log10 decade layout below
    // is colorbar-specific.

    // --- niceNumbersForLog10 --------------------------------------------

    #[test]
    fn nice_numbers_log_small_range_unit_spacing() {
        // log10(1)=0 .. log10(1000)=3, 5 ticks: range 3 <= 5 -> spacing 1.
        let (low, high, spacing, nfrac) = nice_numbers_for_log10(0.0, 3.0, 5);
        assert_eq!((low, high, spacing), (0, 3, 1));
        assert_eq!(nfrac, 0);
    }

    #[test]
    fn nice_numbers_log_wide_range_spacing_above_one() {
        // 0 .. 12 decades, 5 ticks: range 12 > 5 -> spacing floor(12/5) = 2.
        let (low, high, spacing, _nfrac) = nice_numbers_for_log10(0.0, 12.0, 5);
        assert_eq!(spacing, 2);
        // graphmin/max re-floored/ceiled onto the spacing grid.
        assert_eq!(low % 2, 0);
        assert_eq!(high % 2, 0);
        assert!(low <= 0 && high >= 12);
    }

    // --- arange ----------------------------------------------------------

    /// numpy fills `start + i*((start+step)-start)`, so a tick next to zero
    /// can be `-1.69e-21` and print `-0.000000` (silx reference output).
    #[test]
    fn linear_ticks_use_numpy_arange_delta() {
        let t = tick_layout_with(
            -5.943331463522456e-06,
            3.468768710203249e-06,
            Normalization::Linear,
            11,
            Some(TickDisplay::Standard),
            &|_| 0.0,
        );
        let labels: Vec<String> = t.ticks.iter().map(|&v| t.format.format(v)).collect();
        assert_eq!(labels[6], "-0.000000");
    }

    #[test]
    fn arange_is_stop_exclusive() {
        // numpy arange(0, 10, 2) -> [0, 2, 4, 6, 8]; 10 is excluded.
        assert_eq!(arange(0.0, 10.0, 2.0), vec![0.0, 2.0, 4.0, 6.0, 8.0]);
    }

    #[test]
    fn arange_zero_or_negative_step_is_empty() {
        assert!(arange(0.0, 10.0, 0.0).is_empty());
        assert!(arange(0.0, 10.0, -1.0).is_empty());
    }

    #[test]
    fn arange_empty_when_start_at_or_above_stop() {
        assert!(arange(5.0, 5.0, 1.0).is_empty());
        assert!(arange(6.0, 5.0, 1.0).is_empty());
    }

    // --- computeLogSubTicks ---------------------------------------------

    #[test]
    fn log_sub_ticks_are_2_to_9_multiples_in_bounds() {
        // For decade 1 within [1, 100]: 2..9 (all in-bounds); for decade 10:
        // 20..90 (all in-bounds). 100 is the high bound (10*10 excluded by the
        // 2..10 loop anyway).
        let subs = compute_log_sub_ticks(&[1.0, 10.0], 1.0, 100.0);
        assert!(subs.contains(&2.0));
        assert!(subs.contains(&9.0));
        assert!(subs.contains(&20.0));
        assert!(subs.contains(&90.0));
        // Multiples outside [low, high] are dropped: 0.x can't occur here, but
        // the upper decade's 10*index beyond 100 would be; none exceed 100.
        assert!(subs.iter().all(|&s| (1.0..=100.0).contains(&s)));
    }

    #[test]
    fn log_sub_ticks_empty_for_no_ticks() {
        assert!(compute_log_sub_ticks(&[], 1.0, 100.0).is_empty());
    }

    // --- tick_layout (integration over the layout, still pure) ----------

    #[test]
    fn tick_layout_equal_range_has_no_ticks() {
        let layout = tick_layout(3.0, 3.0, Normalization::Linear, 5);
        assert!(layout.ticks.is_empty());
        assert!(layout.sub_ticks.is_empty());
    }

    #[test]
    fn tick_layout_linear_ticks_within_padded_range() {
        // [0, 10] linear: ticks are multiples of 2 from 0 (stop-exclusive).
        let layout = tick_layout(0.0, 10.0, Normalization::Linear, 5);
        assert_eq!(layout.ticks, vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        assert!(layout.sub_ticks.is_empty());
        assert_eq!(layout.format, TickFormat::Standard(0));
    }

    #[test]
    fn tick_layout_log_produces_decades_and_subticks() {
        // [1, 1000] log, 5 ticks: spacing 1 -> decades 1, 10, 100 (10^3 = 1000
        // excluded as the stop), plus 2..9 sub-ticks per decade.
        let layout = tick_layout(1.0, 1000.0, Normalization::Log, 5);
        assert_eq!(layout.ticks, vec![1.0, 10.0, 100.0]);
        // Every major tick lies inside [vmin, vmax].
        assert!(layout.ticks.iter().all(|&t| (1.0..=1000.0).contains(&t)));
        // Sub-ticks exist (spacing == 1) and lie within the decade bounds.
        assert!(!layout.sub_ticks.is_empty());
        assert!(
            layout
                .sub_ticks
                .iter()
                .all(|&t| (1.0..=1000.0).contains(&t))
        );
    }

    #[test]
    fn tick_layout_non_log_norms_use_linear_layout() {
        // sqrt/gamma/arcsinh all fall back to linear nice numbers (silx only
        // branches on LogarithmicNormalization), so the tick *values* match the
        // linear layout for the same range.
        let linear = tick_layout(0.0, 10.0, Normalization::Linear, 5).ticks;
        for norm in [
            Normalization::Sqrt,
            Normalization::Gamma,
            Normalization::Arcsinh,
        ] {
            assert_eq!(tick_layout(0.0, 10.0, norm, 5).ticks, linear, "{norm:?}");
        }
    }

    // --- guess_format ----------------------------------------------------

    #[test]
    fn guess_format_switches_to_scientific_for_wide_labels() {
        // Short standard labels stay standard.
        let six_px = |s: &str| 6.0 * s.chars().count() as f32;
        let short = guess_format(&[0.0, 2.0, 4.0], 0, &six_px);
        assert_eq!(short, TickFormat::Standard(0));
        let wide = guess_format(&[0.0, 123456789.0], 0, &six_px);
        assert_eq!(wide, TickFormat::Scientific);
    }

    #[test]
    fn guess_format_compares_the_widest_label_with_35_px() {
        // silx: scientific only when the widest label is wider than
        // _WIDTH_DISP_VAL - _LINE_WIDTH = 35 px.
        let at = |w: f32| guess_format(&[1.0], 0, &move |_: &str| w);
        assert_eq!(at(35.0), TickFormat::Standard(0));
        assert_eq!(at(35.5), TickFormat::Scientific);
        // The widest of the ticks decides, not the first.
        let by_len = |s: &str| s.len() as f32 * 5.0;
        assert_eq!(
            guess_format(&[1.0, 12345678.0], 0, &by_len),
            TickFormat::Scientific
        );
    }

    #[test]
    fn tick_format_renders_each_style() {
        assert_eq!(TickFormat::Standard(2).format(1.5), "1.50");
        assert_eq!(TickFormat::Standard(0).format(3.0), "3");
        assert_eq!(TickFormat::Scientific.format(12345.0), "1e+04");
        assert_eq!(TickFormat::Scientific.format(0.0), "0e+00");
        assert_eq!(TickFormat::Scientific.format(0.002), "2e-03");
    }

    // --- end-label format ------------------------------------------------

    #[test]
    fn end_label_uses_g_for_moderate_values() {
        // 0 -> "0"; values with 0 <= log10(abs) < 7 use %.7g (trimmed).
        assert_eq!(format_end_label(0.0), "0");
        assert_eq!(format_end_label(1.0), "1");
        assert_eq!(format_end_label(123.456), "123.456");
        // log10(9_999_999) < 7 -> still %.7g.
        assert_eq!(format_end_label(9_999_999.0), "9999999");
    }

    #[test]
    fn end_label_uses_scientific_for_large_and_small() {
        // log10(abs) >= 7 -> %.2e.
        assert_eq!(format_end_label(1.0e8), "1.00e+08");
        // log10(abs) < 0 -> %.2e (negative log10).
        assert_eq!(format_end_label(0.5), "5.00e-01");
        // Negative large magnitude.
        assert_eq!(format_end_label(-2.0e9), "-2.00e+09");
    }

    #[test]
    fn end_label_gate_delegates_in_range_to_g_else_scientific() {
        // `0 <= log10(abs) < 7` -> `%.7g` (via format_significant); else `%.2e`.
        assert_eq!(format_end_label(0.0), "0");
        assert_eq!(format_end_label(1.0), "1");
        assert_eq!(format_end_label(1234.5), "1234.5");
        // log10(0.001) = -3 is below the gate -> the `%.2e` branch.
        assert_eq!(format_end_label(0.001), "1.00e-03");
        // R2-25: 9999999.9 is inside the `< 7` gate (log10 ≈ 6.9999999) but
        // its `%.7g` rounds up across the decade to 1e7 -> silx `"%.7g"` gives
        // "1e+07", not "10000000" (the pre-rounding-exponent bug).
        assert_eq!(format_end_label(9999999.9), "1e+07");
    }

    // --- optimal_nb_ticks ------------------------------------------------

    #[test]
    fn optimal_nb_ticks_rounds_half_to_even_like_python() {
        // `int(round(0.5 * 5))` = round(2.5) = 2; round(3.5) = 4.
        assert_eq!(optimal_nb_ticks(5.0, 0.5), 2);
        assert_eq!(optimal_nb_ticks(7.0, 0.5), 4);
        assert_eq!(optimal_nb_ticks(11.0, 0.5), 6); // round(5.5) = 6
    }

    #[test]
    fn optimal_nb_ticks_floors_at_two() {
        // round(density * length); never below 2.
        assert_eq!(optimal_nb_ticks(0.0, DEFAULT_TICK_DENSITY), 2); // round(0) -> max(2,0)
        assert_eq!(optimal_nb_ticks(10.0, DEFAULT_TICK_DENSITY), 2); // round(0.15) = 0 -> 2
        // 0.015 * 400 = 6.
        assert_eq!(optimal_nb_ticks(400.0, DEFAULT_TICK_DENSITY), 6);
    }

    // --- silx 5 px margin (ColorScaleBar._TEXT_MARGIN) ----------------------

    #[test]
    fn tick_pos_keeps_the_text_margin_and_truncates_like_silx() {
        // `_TickBar._paintTick`: int((h - 2*margin - 1) * relPos + margin),
        // relPos = 1 - frac; frac 1 (vmax) -> margin, frac 0 -> h - margin - 1.
        assert_eq!(tick_offset(200.0, 1.0), 5.0);
        assert_eq!(tick_offset(200.0, 0.0), 194.0); // 189 + 5
        assert_eq!(tick_offset(200.0, 0.5), 99.0); // int(94.5 + 5)
        assert_eq!(tick_offset(200.0, 0.333), 131.0); // int(189 * 0.667 + 5)
    }

    #[test]
    fn gradient_rect_is_inset_by_the_text_margin() {
        // `_ColorScale.paintEvent`: QRect(0, margin, w - 1, h - 2*margin - 1)
        // drawn with a 1 px pen, which covers one pixel past that rect.
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let bar = Rect::from_min_max(pos2(10.0, 20.0), pos2(35.0, 220.0));
        let g = w.gradient_rect(bar);
        assert_eq!(g.top(), 25.0);
        assert_eq!(g.bottom(), 25.0 + 200.0 - 2.0 * 5.0);
        assert_eq!((g.left(), g.right()), (10.0, 35.0));
    }

    // --- vertical layout (ColorScaleBar grid) -----------------------------

    #[test]
    fn vertical_bar_sits_right_of_its_ticks_between_the_end_label_rows() {
        // ColorScaleBar: max label row 0, tickbar (col 0, right-aligned) next to
        // the colorscale (col 1) in row 1, min label row 2.
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(120.0, 300.0));
        let bar = w.bar_rect(rect);
        assert_eq!(bar.right(), rect.right());
        assert_eq!(bar.width(), BAR_THICKNESS);
        assert_eq!(bar.top(), END_LABEL_HEIGHT);
        assert_eq!(bar.bottom(), 300.0 - END_LABEL_HEIGHT);
        let hidden = w.with_min_max_visible(false);
        let bar = hidden.bar_rect(rect);
        assert_eq!((bar.top(), bar.bottom()), (0.0, 300.0));
    }

    #[test]
    fn vertical_tick_lines_end_at_the_bar_and_labels_start_in_the_gutter() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(120.0, 300.0));
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.paint(&ui.painter().clone(), rect, Color32::WHITE);
        });
        for clipped in out.shapes {
            if let egui::Shape::LineSegment { points, .. } = clipped.shape {
                shapes.push(points);
            }
        }
        let bar = w.bar_rect(rect);
        assert!(!shapes.is_empty(), "ticks are line segments");
        for p in shapes {
            assert_eq!(p[1].x, bar.left(), "tick line ends on the bar");
            assert_eq!(p[0].x, bar.left() - LINE_WIDTH, "major tick is 10 px");
        }
    }

    // --- no colormap (ColorScaleBar.setColormap(None)) -----------------------

    #[test]
    fn without_colormap_shows_no_labels_no_ticks_and_no_gradient() {
        let w = ColorBarWidget::empty();
        assert!(w.colormap.is_none());
        // `_updateMinMax` with minVal None: empty text and tooltip.
        assert_eq!(w.end_label_texts(), Some((String::new(), String::new())));
        assert_eq!(w.end_label_tooltips(), (String::new(), String::new()));
        // `computeTicks` with vmin == vmax (both None): no ticks.
        assert_eq!(w.value_at_frac(0.5), None);
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(120.0, 300.0));
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.paint(&ui.painter().clone(), rect, Color32::WHITE);
        });
        let (mut filled, mut ticks) = (0, 0);
        let mut outline = None;
        for clipped in out.shapes {
            match clipped.shape {
                egui::Shape::Rect(r) if r.fill != Color32::TRANSPARENT => filled += 1,
                egui::Shape::Rect(r) => outline = Some(r.stroke.color),
                egui::Shape::LineSegment { .. } => ticks += 1,
                _ => {}
            }
        }
        assert_eq!((filled, ticks), (0, 0));
        // The Disabled WindowText pen: dimmer than the active foreground.
        assert_ne!(outline, Some(Color32::WHITE));
        assert!(outline.is_some(), "the empty outline is still drawn");
    }

    // --- widget plumbing -------------------------------------------------

    #[test]
    fn new_defaults_to_vertical_no_legend() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        assert_eq!(w.orientation, ColorBarOrientation::Vertical);
        assert!(w.legend.is_empty());
    }

    #[test]
    fn builders_set_orientation_and_legend() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0))
            .with_orientation(ColorBarOrientation::Horizontal)
            .with_legend("Intensity");
        assert_eq!(w.orientation, ColorBarOrientation::Horizontal);
        assert_eq!(w.legend, "Intensity");
    }

    // --- vertical legend centering --------------------------------------

    /// The rotated vertical legend must land its *visual* center on the strip
    /// center. epaint rotates a raw [`TextShape`] about `self.pos` (the galley
    /// origin), so the galley center renders at `pos + Rot(angle)*galley_center`
    /// — placing it at the target requires `pos = center - Rot(angle)*galley_center`,
    /// which the safe [`TextShape::with_angle_and_anchor`] + pre-subtract idiom
    /// expresses. The old `center + (H/2, -W/2)` offset instead lands the center
    /// at `center + (H, -W)` (wrong sign), pushing a long legend off the strip.
    #[test]
    fn vertical_legend_visual_center_lands_at_strip_center() {
        use egui::epaint::TextShape;
        use egui::vec2;

        let ctx = egui::Context::default();
        let mut galley = None;
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            galley = Some(ui.painter().layout_no_wrap(
                "Intensity [counts]".to_owned(),
                FontId::proportional(TICK_FONT_SIZE),
                Color32::WHITE,
            ));
        });
        let galley = galley.expect("run closure executes once");
        assert!(
            galley.rect.width() > 40.0,
            "fixture legend should be wide so a sign error is visible"
        );

        let angle = -std::f32::consts::FRAC_PI_2;
        let center = egui::Pos2::new(312.0, 480.0);

        // Fixed construction (matches chrome::draw_rotated_label): pre-subtract
        // the galley center, then anchor CENTER_CENTER so the visual center lands
        // exactly on `center`.
        let pos = center - galley.rect.center().to_vec2();
        let fixed = TextShape::new(pos, galley.clone(), Color32::WHITE)
            .with_angle_and_anchor(angle, Align2::CENTER_CENTER);
        let c = fixed.visual_bounding_rect().center();
        // Allow ~1px: we center the galley *layout box* (`galley.rect.center()`)
        // while `visual_bounding_rect` reports the *ink* AABB, and font metrics
        // (line gap / descent) make the two differ by under a pixel. The wrong-sign
        // bug below is ~90px off, so the threshold separates them unambiguously.
        assert!(
            (c.x - center.x).abs() < 2.0 && (c.y - center.y).abs() < 2.0,
            "fixed legend center {c:?} should sit on strip center {center:?}"
        );

        // Old construction: raw `shape.angle` + `center + (H/2, -W/2)` offset.
        // It lands the visual center at `center + (H, -W)` — far off for a wide
        // legend. Guards against a regression back to the buggy offset.
        let half = vec2(galley.size().y * 0.5, -galley.size().x * 0.5);
        let mut old = TextShape::new(center + half, galley, Color32::WHITE);
        old.angle = angle;
        let oc = old.visual_bounding_rect().center();
        assert!(
            (oc - center).length() > 10.0,
            "old offset should be visibly off-center, got {oc:?} vs {center:?}"
        );
    }

    // --- hover value, end-label tooltips, min/max, ticks number, display type

    #[test]
    fn value_at_frac_reverts_the_normalization_like_silx() {
        // ColorScaleBar.getValueFromRelativePosition (ColorBar.py:600-620).
        let lin = ColorBarWidget::new(Colormap::viridis(10.0, 20.0));
        assert_eq!(lin.value_at_frac(0.5), Some(15.0));
        assert_eq!(
            lin.value_at_frac(2.0),
            Some(20.0),
            "frac is clipped to [0, 1]"
        );
        let log = ColorBarWidget::new(
            Colormap::viridis(1.0, 100.0).with_normalization(Normalization::Log),
        );
        assert!((log.value_at_frac(0.5).unwrap() - 10.0).abs() < 1e-9);
        let gamma = ColorBarWidget::new(
            Colormap::viridis(0.0, 1.0)
                .with_normalization(Normalization::Gamma)
                .with_gamma(2.0),
        );
        assert!((gamma.value_at_frac(0.25).unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn end_label_tooltips_are_full_precision_reprs() {
        // ColorBar.py:434-436: tooltip = repr(value).
        let w = ColorBarWidget::new(Colormap::viridis(0.1234567891, 1e-5));
        let (lo, hi) = w.end_label_tooltips();
        assert_eq!(lo, "0.1234567891");
        assert_eq!(hi, "1e-05");
    }

    #[test]
    fn min_max_labels_can_be_hidden() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        assert_eq!(w.end_label_texts(), Some(("0".into(), "1".into())));
        let w = w.with_min_max_visible(false);
        assert_eq!(w.end_label_texts(), None);
    }

    #[test]
    fn ticks_number_overrides_the_density() {
        let w = ColorBarWidget::new(Colormap::viridis(0.0, 1.0));
        assert_eq!(w.nb_ticks(400.0), 6);
        assert_eq!(w.with_ticks_number(Some(3)).nb_ticks(400.0), 3);
        let dense = ColorBarWidget::new(Colormap::viridis(0.0, 1.0)).with_ticks_density(0.03);
        assert_eq!(dense.nb_ticks(400.0), 12);
    }

    #[test]
    fn forced_display_type_overrides_the_guess() {
        let std = ColorBarWidget::new(Colormap::viridis(0.0, 1e9))
            .with_display_type(Some(TickDisplay::Standard))
            .tick_layout(5, &|s: &str| s.len() as f32 * 6.0)
            .expect("has a colormap");
        assert!(matches!(std.format, TickFormat::Standard(_)));
        let sci = ColorBarWidget::new(Colormap::viridis(0.0, 1.0))
            .with_display_type(Some(TickDisplay::Scientific))
            .tick_layout(5, &|s: &str| s.len() as f32 * 6.0)
            .expect("has a colormap");
        assert_eq!(sci.format, TickFormat::Scientific);
    }
}
