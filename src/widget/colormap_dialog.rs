use crate::core::backend::ItemHandle;
use crate::core::colormap::{AutoscaleMode, Colormap, ColormapName, Normalization};
use crate::core::histogram::compute_histogram;
use crate::core::marker::{Marker, MarkerConstraint, MarkerFilter};
use crate::core::plot::{BackendLook, DataMargins, DataRange, Plot};
use crate::core::transform::{Scale, Transform};
use crate::core::triangles::Triangles;
use crate::widget::detached::blocked_by_modal;
use crate::widget::fusion_slider::FusionSlider;
use crate::widget::high_level::{ImageGeometry, Plot2D};
use crate::widget::icons;
use crate::widget::palette::FusionEnabled;
use crate::widget::plot_widget::{PlotInteractionMode, PlotView};

/// What the histogram area shows (silx `ColormapDialog.DisplayMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayMode {
    /// One bar over the data range.
    #[default]
    Range,
    /// The distribution of the data.
    Histogram,
}

impl DisplayMode {
    /// The silx value (`"range"` / `"histogram"`).
    pub fn name(self) -> &'static str {
        match self {
            DisplayMode::Range => "range",
            DisplayMode::Histogram => "histogram",
        }
    }

    /// Inverse of [`Self::name`].
    pub fn from_name(name: &str) -> Option<Self> {
        [DisplayMode::Range, DisplayMode::Histogram]
            .into_iter()
            .find(|m| m.name() == name)
    }
}

/// What the dialog reads besides the colormap (silx `setData` / `setItem`):
/// the pixels for the histogram and autoscale, and the view rectangle for
/// "Visible Area". Every field is optional; [`Default`] is "no data".
#[derive(Clone, Copy, Debug, Default)]
pub struct ColormapSource<'a> {
    /// Raw scalar pixels, row-major.
    pub pixels: Option<&'a [f64]>,
    /// Width of the image `pixels` come from.
    pub image_width: usize,
    /// `(x, y)` of each value when `pixels` are a scatter's: "Visible Area" and
    /// "Selection" then take the points inside the rectangle, not an image grid.
    pub points: Option<(&'a [f64], &'a [f64])>,
    /// `(min, max)` to autoscale to when `pixels` is `None` (the image's
    /// aggregated stats).
    pub stats_range: Option<(f64, f64)>,
    /// Data rectangle `(x_min, x_max, y_min, y_max)` "Visible Area" scales to;
    /// `None` hides "Visible Area" and "Selection". An empty rectangle shows
    /// them for an item with no visible area (silx `getVisibleBounds` None).
    pub visible_bounds: Option<(f64, f64, f64, f64)>,
    /// A number that changes when `pixels` do (silx `ItemChangedType.DATA`):
    /// the dialog bins and autoscales the data anew.
    pub revision: u64,
}

impl<'a> ColormapSource<'a> {
    /// The source a plot offers: the item whose colormap the dialog edits
    /// (silx `setItem`; `pixels` are its `colormapped_data`, fetched
    /// by the caller so they outlive the source). A scatter has `points` and no
    /// `image_width`.
    fn from_plot(plot: &'a Plot2D, pixels: Option<&'a [f64]>) -> Self {
        let stats = plot.dialog_item().and_then(|h| plot.image_stats(h));
        Self {
            pixels,
            image_width: stats.as_ref().map_or(0, |s| s.width as usize),
            points: plot.dialog_item().and_then(|h| plot.scatter_points(h)),
            stats_range: stats
                .as_ref()
                .and_then(|s| s.scalar.as_ref())
                .and_then(|sc| Some((sc.min?, sc.max?))),
            visible_bounds: None,
            revision: plot
                .dialog_item()
                .and_then(|h| plot.item_data_revision(h))
                .unwrap_or(0),
        }
    }
}

/// A plot id for a plot the dialog draws itself. Plot ids key the shared GPU
/// scene store and the caller picks them (usually from 0), so these count down
/// from the top of the range and never meet a caller's.
fn internal_plot_id() -> crate::core::plot::PlotId {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    NEXT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed)
}

/// A widget for interactively configuring the colormap of a Plot2D.
pub struct ColormapDialog {
    /// The lookup table (silx `getColormapLUT`); [`Self::name`] names it.
    pub lut: Vec<[u8; 4]>,
    /// Cursor colour of the lookup table (silx `cursorColorForColormap`).
    pub cursor_color: [u8; 4],
    pub normalization: Normalization,
    pub vmin: f64,
    pub vmax: f64,
    /// Whether the lower bound autoscales to the data (silx `_BoundaryWidget`'s
    /// per-bound "Auto scale" toggle, `Colormap(vmin=None, …)`). Independent of
    /// [`Self::vmax_auto`], so "pin vmax, let vmin track" is representable.
    pub vmin_auto: bool,
    /// Whether the upper bound autoscales to the data (silx per-bound "Auto
    /// scale", `Colormap(vmax=None)`).
    pub vmax_auto: bool,

    /// The colormap that owns the autoscale mode and percentiles (silx
    /// `Colormap.setAutoscaleMode` / `setAutoscalePercentiles`); the mode combo
    /// box and percentile fields read and write it, and `Self::build_colormap`
    /// carries both into the applied colormap.
    pub colormap: Colormap,

    // Gamma for Gamma normalization
    pub gamma: f32,

    /// RGBA color used for Not-A-Number values, fed into the applied colormap
    /// (silx `Colormap.setNaNColor`). Defaults to silx's
    /// `Colormap._DEFAULT_NAN_COLOR`: fully transparent white `(255, 255, 255,
    /// 0)`.
    pub nan_color: [u8; 4],

    /// Data-distribution histogram drawn behind the colormap range (silx
    /// `ColormapDialog.setHistogram`/`getHistogram`): `(counts, edges)` with
    /// `counts.len() + 1 == edges.len()`. `None` until set via
    /// [`Self::set_histogram`] or auto-computed from the active image.
    histogram: Option<(Vec<u64>, Vec<f64>)>,
    /// Whether [`Self::histogram`] came from [`Self::set_histogram`]
    /// (user-provided). A user histogram is never overwritten by the
    /// auto-compute path — silx prefers the dialog-set histogram over the
    /// image-derived one (`_computeNormalizedHistogram`).
    histogram_user_set: bool,
    /// The active image has no finite value (silx `computeDataRange` warns
    /// "Image data does not contain any real value" and uses `(1, 1, 10)`).
    no_real_data: bool,
    /// Normalization the auto-computed histogram was binned for. Lets the dialog
    /// recompute only when the normalization changes (log vs linear bins),
    /// mirroring silx's per-norm `_histogramData` cache instead of rebinning the
    /// whole image every frame.
    histogram_norm: Option<Normalization>,
    /// [`ColormapSource::revision`] of the last draw.
    source_revision: u64,
    /// Data set with [`Self::set_data`]; it replaces the plot's active image as
    /// the source of the histogram and of the autoscale (silx `setData`).
    data: Option<Vec<f64>>,
    display_mode: DisplayMode,
    /// `[minimum, min_positive, maximum]` set with [`Self::set_data_range`]
    /// (silx `setDataRange`); it replaces the range computed from the data.
    data_range: Option<[f64; 3]>,
    /// Whether the dialog was open on the previous frame, to detect the
    /// open transition and refresh the auto histogram from current image data
    /// on (re)open (silx recomputes on `setData`).
    was_open: bool,
    /// The NaN colour picker's state; `Color32` is premultiplied and would
    /// drop the RGB of a transparent [`Self::nan_color`].
    nan_picker: egui::ecolor::Hsva,
    /// The last pointer press was on the dialog: an embedded window's
    /// stand-in for window focus.
    active: bool,

    win: crate::widget::detached::DetachedWindow,
    pub open: bool,
    /// Modal dialogs end with OK/Cancel, non-modal ones with Close/Reset
    /// (silx `ColormapDialog.setModal`, `_buttonsModal`/`_buttonsNonModal`).
    pub modal: bool,
    /// What Reset/Cancel revert to: the state when the dialog was opened or
    /// last accepted (silx `_colormapStoredState`).
    stored: Option<Settings>,
    /// The caller's colormap as [`Self::ui`] last left it; a different one on
    /// the next frame was changed outside the dialog.
    host: Option<Colormap>,
    /// [`Self::follow`] loaded an outside edit that [`Self::ui`] has not drawn.
    reloaded: bool,
    /// The plot item whose colormap [`Self::show`] last loaded.
    item: Option<ItemHandle>,
    /// Geometry of the active image, for the "Fixed scale on" buttons. The
    /// owner of the plot sets it (the plot has no public getter).
    pub image_geometry: ImageGeometry,
    /// "Selection" toggled on: the next rectangle drawn on the plot is passed
    /// to [`Self::finish_selection`] (silx `_roiForColormapManager`).
    pub selecting: bool,
    /// The finished selection rectangle, applied by the next [`Self::ui`].
    selection: Option<(f64, f64, f64, f64)>,
    /// The saturation slider's value while it is held (silx tracking off:
    /// the colormap changes on release).
    saturation_drag: Option<u8>,
    /// Which histogram marker the current drag holds.
    dragging: Option<Bound>,
    /// The plot the histogram is drawn in (silx `_ColormapHistogram`).
    histogram_plot: Plot,
    /// Data area of the histogram plot as last drawn: the strip and the
    /// outline are sized in pixels.
    histogram_area: Option<egui::Rect>,
}

/// The editable colormap settings Reset/Cancel restore.
#[derive(Clone, PartialEq)]
struct Settings {
    lut: Vec<[u8; 4]>,
    cursor_color: [u8; 4],
    normalization: Normalization,
    /// `None` while the bound autoscales (silx `getVRange`).
    vmin: Option<f64>,
    vmax: Option<f64>,
    autoscale_mode: AutoscaleMode,
    percentiles: (f64, f64),
    gamma: f32,
    nan_color: [u8; 4],
}

/// A colormap bound, as grabbed on the histogram range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    Min,
    Max,
    /// The gamma marker (Gamma normalization only).
    Gamma,
}

/// The normalization combo box entries, in silx's order
/// (`ColormapDialog.__init__`).
const NORMALIZATIONS: [(Normalization, &str); 5] = [
    (Normalization::Linear, "Linear"),
    (Normalization::Gamma, "Gamma correction"),
    (Normalization::Arcsinh, "Arcsinh"),
    (Normalization::Log, "Logarithmic"),
    (Normalization::Sqrt, "Square root"),
];

/// silx `colormap-norm-<name>` icon of a normalization (`ColormapDialog`
/// normalization combo).
fn normalization_icon(norm: Normalization) -> &'static str {
    match norm {
        Normalization::Linear => "colormap-norm-linear",
        Normalization::Gamma => "colormap-norm-gamma",
        Normalization::Arcsinh => "colormap-norm-arcsinh",
        Normalization::Log => "colormap-norm-log",
        Normalization::Sqrt => "colormap-norm-sqrt",
    }
}

/// silx draws the histogram with the matplotlib backend, whose outward y
/// ticks are clipped to the figure: what remains is one pixel in the area's
/// left column at each of the six ticks 0, 0.2 ... 1 of the normalised axis,
/// on the row matplotlib snaps the tick's position to.
fn histogram_left_ticks(t: &Transform) -> [f32; 6] {
    std::array::from_fn(|i| t.data_to_pixel(0.0, i as f64 / 5.0).y.round())
}

/// silx's `ColormapPercentilesWidget` layout margin.
const PERCENTILE_MARGIN: f32 = 9.0;

/// Its height: the margins around the 26 px `QSpinBox`.
const PERCENTILE_WIDGET_HEIGHT: f32 = PERCENTILE_MARGIN + 26.0 + PERCENTILE_MARGIN;

/// silx `_AutoscaleModeComboBox.DATA` tooltips.
fn autoscale_mode_tooltip(mode: AutoscaleMode) -> &'static str {
    match mode {
        AutoscaleMode::MinMax => "Use the data min/max",
        AutoscaleMode::Stddev3 => "Use the data mean ± 3 × standard deviation",
        AutoscaleMode::Percentile => "Use n'st to (100-n)'th percentile of data",
    }
}

fn normalization_label(norm: Normalization) -> &'static str {
    NORMALIZATIONS
        .iter()
        .find(|(n, _)| *n == norm)
        .map_or("", |(_, label)| label)
}

/// Qt `AdaptiveDecimalStepType`, as measured on silx's `_gammaSpinBox`: an
/// arrow press moves by a hundredth of the value's power of ten (2.0 -> 2.1,
/// 10 -> 11), and down from an exact power of ten by a tenth of that (1 ->
/// 0.99); results keep the box's 4 decimals.
pub(crate) fn gamma_step(value: f32, up: bool) -> f32 {
    let lg = f64::from(value).log10();
    let exact = (lg - lg.round()).abs() < 1e-6;
    let exp = (lg + 1e-6).floor() as i32;
    let step = 10f64.powi(exp - if exact && !up { 2 } else { 1 });
    let next = f64::from(value) + if up { step } else { -step };
    ((next * 1e4).round() / 1e4) as f32
}

/// Limits of the gamma spin box (silx `_gammaSpinBox.setRange(0.01, 100.0)`).
const GAMMA_RANGE: (f32, f32) = (0.01, 100.0);

/// Where the gamma marker sits on `[vmin, vmax]` (silx `_updateGammaPosition`:
/// the value that maps to the middle of the colormap).
pub(crate) fn gamma_marker_position(vmin: f64, vmax: f64, gamma: f32) -> f64 {
    let range = vmax - vmin;
    if range > 0.0 {
        vmin + range * 0.5_f64.powf(1.0 / f64::from(gamma))
    } else {
        vmin
    }
}

/// The gamma a marker dragged to `pos` stands for (silx
/// `_histogramRangeMoving`), clipped to the spin box range.
pub(crate) fn gamma_from_marker(pos: f64, vmin: f64, vmax: f64) -> f32 {
    let (lo, hi) = GAMMA_RANGE;
    if vmax < vmin {
        1.0
    } else if pos >= vmax {
        hi
    } else if pos <= vmin {
        lo
    } else {
        ((0.5_f64.ln() / ((pos - vmin) / (vmax - vmin)).ln()) as f32).clamp(lo, hi)
    }
}

/// silx `_BoundaryWidget`'s `FloatEdit`: a right-aligned text field that is
/// read-only while the bound autoscales. The text is kept while editing and
/// committed on Enter or focus loss; returns the new value when it parsed to a
/// finite number different from `value`.
fn bound_field(
    ui: &mut egui::Ui,
    bound: Bound,
    auto: bool,
    value: f64,
    width: f32,
) -> (Option<f64>, egui::Response) {
    let id = ui.scope_id().with(("cmap_bound_field", bound as u8));
    // Only a text the user edited is kept, and only it is read back: the shown
    // one is rounded (silx `__textWasEdited`).
    let edit = ui.data(|d| d.get_temp::<String>(id));
    let mut edited = edit.is_some();
    let mut text = edit.unwrap_or_else(|| crate::widget::profile_window::format_g(value));
    // Room for the leading toggle the caller paints over the frame.
    let response = ui
        .scope(|ui| {
            ui.set_max_width(width);
            crate::widget::form::line_edit_with(
                ui,
                id,
                &mut text,
                crate::widget::form::LineEditSpec {
                    left_inset: BOUND_FIELD_ICON_INSET,
                    editable: !auto,
                    ..crate::widget::form::LineEditSpec::FLOAT_EDIT
                },
            )
        })
        .inner;
    edited |= response.changed();
    if response.has_focus() {
        if edited {
            ui.data_mut(|d| d.insert_temp(id, text));
        }
        return (None, response);
    }
    ui.data_mut(|d| d.remove_temp::<String>(id));
    if !response.lost_focus() || !edited {
        return (None, response);
    }
    let committed = text
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v != value);
    (committed, response)
}

/// silx `_BoundaryWidget._autoToggleAction` as `QLineEdit` shows it: a
/// `QLineEditIconButton` of `iconSize + 6` by `iconSize + 2` (16 px icon),
/// `iconSize / 4` in from the left and centred on the frame's height
/// (`positionSideWidgets`, qlineedit_p.cpp:521-548; `sideWidgetParameters`,
/// 488-497; `PM_LineEditIconMargin`, qcommonstyle.cpp:4784). It paints only
/// the icon, centred (`paintEvent`, 347-356).
fn bound_toggle(
    ui: &mut egui::Ui,
    bound: Bound,
    frame: egui::Rect,
    icon: &'static str,
) -> egui::Response {
    const ICON: f32 = 16.0;
    let slot = egui::Rect::from_min_size(
        frame.min + egui::vec2(ICON / 4.0, ((frame.height() - (ICON + 2.0)) / 2.0).floor()),
        egui::vec2(ICON + 6.0, ICON + 2.0),
    );
    let response = ui
        .interact(
            slot,
            ui.scope_id().with(("cmap_bound_toggle", bound as u8)),
            egui::Sense::click(),
        )
        .on_hover_text("Toggle auto scale");
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Toggle auto scale"));
    icons::paint_icon(
        ui,
        egui::Rect::from_min_size(slot.min + egui::vec2(3.0, 1.0), egui::vec2(ICON, ICON)),
        icon,
        icons::IconMode::Normal,
    );
    response
}

/// The text origin in a bound field: past the frame and `horizontalMargin`,
/// plus the leading action's margin (4) and width (22) (`effectiveTextMargin`,
/// qlineedit_p.cpp:667-685).
const BOUND_FIELD_ICON_INSET: i8 = crate::widget::form::LINE_EDIT_TEXT_INSET + 4 + 22;

/// Pixels of a row-major `width`-wide image under the data rectangle
/// `(xmin, xmax, ymin, ymax)` — silx `setColormapRangeFromDataBounds`
/// (ColormapDialog.py:1511-1516), including its int truncation and ceil.
pub(crate) fn pixels_in_bounds(
    pixels: &[f64],
    width: usize,
    geometry: &ImageGeometry,
    bounds: (f64, f64, f64, f64),
) -> Vec<f64> {
    if width == 0 {
        return Vec::new();
    }
    let height = pixels.len() / width;
    let (xmin, xmax, ymin, ymax) = bounds;
    let (ox, oy) = geometry.origin;
    let (sx, sy) = geometry.scale;
    let start = |v: f64, o: f64, s: f64| ((v - o) / s).trunc().max(0.0) as usize;
    let stop = |v: f64, o: f64, s: f64| ((v - o) / s).ceil().max(0.0) as usize;
    let (x0, x1) = (start(xmin, ox, sx), stop(xmax, ox, sx).min(width));
    let (y0, y1) = (start(ymin, oy, sy), stop(ymax, oy, sy).min(height));
    let mut out = Vec::new();
    for row in y0..y1 {
        if x0 < x1 {
            out.extend_from_slice(&pixels[row * width + x0..row * width + x1]);
        }
    }
    out
}

/// Values of the scatter points inside `(xmin, xmax, ymin, ymax)`, edges
/// included (silx `setColormapRangeFromDataBounds`,
/// ColormapDialog.py:1518-1525).
fn values_at_points_in_bounds(
    values: &[f64],
    (x, y): (&[f64], &[f64]),
    (xmin, xmax, ymin, ymax): (f64, f64, f64, f64),
) -> Vec<f64> {
    values
        .iter()
        .zip(x.iter().zip(y))
        .filter(|&(_, (x, y))| (xmin..=xmax).contains(x) && (ymin..=ymax).contains(y))
        .map(|(&value, _)| value)
        .collect()
}

impl Default for ColormapDialog {
    fn default() -> Self {
        Self {
            lut: Colormap::new(ColormapName::Gray, 0.0, 1.0).lut,
            cursor_color: Colormap::new(ColormapName::Gray, 0.0, 1.0).cursor_color,
            normalization: Normalization::Linear,
            vmin: 0.0,
            vmax: 1.0,
            vmin_auto: true,
            vmax_auto: true,
            colormap: Colormap::autoscale(ColormapName::Gray),
            gamma: 2.0,
            // silx Colormap._DEFAULT_NAN_COLOR = (255, 255, 255, 0).
            nan_color: [255, 255, 255, 0],
            histogram: None,
            histogram_user_set: false,
            no_real_data: false,
            histogram_norm: None,
            source_revision: 0,
            data: None,
            display_mode: DisplayMode::default(),
            data_range: None,
            was_open: false,
            active: false,
            nan_picker: Default::default(),
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::unique("colormap_dialog"),
                egui::vec2(352.0, 499.0),
            ),
            open: false,
            modal: false,
            stored: None,
            host: None,
            reloaded: false,
            item: None,
            image_geometry: ImageGeometry::default(),
            selecting: false,
            selection: None,
            saturation_drag: None,
            dragging: None,
            histogram_plot: {
                let mut plot = Plot::new(internal_plot_id());
                plot.look = BackendLook::Matplotlib;
                plot
            },
            histogram_area: None,
        }
    }
}

impl ColormapDialog {
    /// Create a new ColormapDialog.
    pub fn new() -> Self {
        Self::default()
    }

    /// A dialog for one plot, whose window id is unique to that plot.
    pub(crate) fn for_plot(plot: crate::core::plot::PlotId) -> Self {
        Self {
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::unique(("colormap_dialog", plot)),
                egui::vec2(352.0, 499.0),
            ),
            ..Self::default()
        }
    }

    fn settings(&self) -> Settings {
        Settings {
            lut: self.lut.clone(),
            cursor_color: self.cursor_color,
            normalization: self.normalization,
            vmin: (!self.vmin_auto).then_some(self.vmin),
            vmax: (!self.vmax_auto).then_some(self.vmax),
            autoscale_mode: self.colormap.autoscale_mode,
            percentiles: self.colormap.autoscale_percentiles,
            gamma: self.gamma,
            nan_color: self.nan_color,
        }
    }

    /// Remember the current settings as what Reset/Cancel go back to (silx
    /// `storeCurrentState`).
    pub fn store_state(&mut self) {
        self.stored = Some(self.settings());
    }

    /// Whether the settings differ from the stored ones (silx
    /// `_updateResetButton`: `colormap != _colormapStoredState`).
    fn is_modified(&self) -> bool {
        self.stored.as_ref().is_some_and(|s| *s != self.settings())
    }

    /// Revert to the stored settings (silx `resetColormap`). Returns whether
    /// anything changed, so the caller knows to re-apply.
    pub fn reset(&mut self) -> bool {
        let Some(s) = self.stored.clone() else {
            return false;
        };
        if s == self.settings() {
            return false;
        }
        self.lut = s.lut;
        self.cursor_color = s.cursor_color;
        self.normalization = s.normalization;
        self.vmin_auto = s.vmin.is_none();
        self.vmax_auto = s.vmax.is_none();
        self.vmin = s.vmin.unwrap_or(self.vmin);
        self.vmax = s.vmax.unwrap_or(self.vmax);
        self.colormap.autoscale_mode = s.autoscale_mode;
        self.colormap.autoscale_percentiles = s.percentiles;
        self.gamma = s.gamma;
        self.nan_color = s.nan_color;
        true
    }

    /// OK / Close: keep the settings and make them the new reset point.
    pub fn accept(&mut self) {
        self.store_state();
        self.open = false;
    }

    /// Cancel: revert, then close (silx `reject`). Returns whether it reverted.
    pub fn reject(&mut self) -> bool {
        let changed = self.reset();
        self.open = false;
        changed
    }

    /// Pin both bounds to `[vmin, vmax]` (silx `_setColormapRange`).
    pub fn set_range_pinned(&mut self, vmin: f64, vmax: f64) {
        self.vmin = vmin;
        self.vmax = vmax;
        self.vmin_auto = false;
        self.vmax_auto = false;
    }

    /// Scale the colormap to the pixels of `plot`'s dialog image inside the
    /// data rectangle (silx `setColormapRangeFromDataBounds`). No-op when the
    /// rectangle holds no pixel.
    pub fn scale_to_bounds(&mut self, plot: &Plot2D, bounds: (f64, f64, f64, f64)) -> bool {
        let pixels = plot.dialog_item().and_then(|h| plot.colormapped_data(h));
        self.scale_to_source_bounds(&ColormapSource::from_plot(plot, pixels.as_deref()), bounds)
    }

    /// [`Self::scale_to_bounds`] over a [`ColormapSource`] instead of a plot.
    pub fn scale_to_source_bounds(
        &mut self,
        source: &ColormapSource<'_>,
        bounds: (f64, f64, f64, f64),
    ) -> bool {
        let Some(pixels) = source.pixels else {
            return false;
        };
        let subset = match source.points {
            Some(points) => values_at_points_in_bounds(pixels, points, bounds),
            None => pixels_in_bounds(pixels, source.image_width, &self.image_geometry, bounds),
        };
        if subset.is_empty() {
            return false;
        }
        let (lo, hi) = self.autoscale_range(&subset);
        self.set_range_pinned(lo, hi);
        true
    }

    /// A rectangle drawn with "Selection" on: the next [`Self::ui`] scales its
    /// source to it and writes the colormap back. The button stays on, as silx
    /// keeps drawing.
    pub fn finish_selection(&mut self, bounds: (f64, f64, f64, f64)) {
        self.selection = Some(bounds);
    }

    /// The "Autoscale" button (silx `_AutoScaleButton`): both bounds
    /// autoscale, or both are pinned at the values they showed.
    pub(crate) fn set_all_auto(&mut self, auto: bool) {
        self.vmin_auto = auto;
        self.vmax_auto = auto;
    }

    /// The percentile pair as silx's single saturation value
    /// (`fromPercentilesToSaturation`).
    pub(crate) fn saturation(&self) -> u8 {
        let (low, high) = self.colormap.autoscale_percentiles;
        (100.0 - (low + (100.0 - high))).clamp(0.0, 100.0) as u8
    }

    /// Set the percentiles from a saturation in `0..=100`
    /// (`fromSaturationToPercentiles`).
    pub(crate) fn set_saturation(&mut self, saturation: u8) {
        let ignored = 100.0 - f64::from(saturation.min(100));
        self.colormap.autoscale_percentiles = (ignored / 2.0, 100.0 - ignored / 2.0);
    }

    /// An edit of a bound's field (silx `_minValueUpdated` /
    /// `_maxValueUpdated`): the bound is pinned and cannot cross a pinned
    /// opposite bound.
    pub(crate) fn edit_bound(&mut self, bound: Bound, value: f64) {
        match bound {
            Bound::Min => {
                self.vmin = if self.vmax_auto {
                    value
                } else {
                    value.min(self.vmax)
                };
                self.vmin_auto = false;
            }
            Bound::Max => {
                self.vmax = if self.vmin_auto {
                    value
                } else {
                    value.max(self.vmin)
                };
                self.vmax_auto = false;
            }
            Bound::Gamma => {}
        }
    }

    /// Move one bound to `value` from a histogram drag; the bound is pinned.
    /// The marker constraints already keep it from crossing the other one.
    pub(crate) fn drag_bound(&mut self, bound: Bound, value: f64) {
        match bound {
            Bound::Min => {
                self.vmin = value;
                self.vmin_auto = false;
            }
            Bound::Max => {
                self.vmax = value;
                self.vmax_auto = false;
            }
            Bound::Gamma => self.gamma = gamma_from_marker(value, self.vmin, self.vmax),
        }
    }

    /// Provide the data-distribution histogram to display behind the colormap
    /// range, mirroring silx `ColormapDialog.setHistogram(hist, bin_edges)`.
    /// `counts` are per-bin sample counts and `edges` the `counts.len() + 1` bin
    /// boundaries (ascending). A user-set histogram takes precedence over the
    /// image-derived one until [`Self::clear_histogram`].
    pub fn set_histogram(&mut self, counts: Vec<u64>, edges: Vec<f64>) {
        self.histogram = Some((counts, edges));
        self.histogram_user_set = true;
    }

    /// The currently displayed histogram as `(counts, edges)`, if any (silx
    /// `getHistogram`).
    pub fn histogram(&self) -> Option<(&[u64], &[f64])> {
        self.histogram
            .as_ref()
            .map(|(c, e)| (c.as_slice(), e.as_slice()))
    }

    /// Use `data` instead of the plot's image for the histogram and the
    /// autoscale; `None` goes back to the plot (silx `setData`). Drops the
    /// histogram and the data range set before.
    pub fn set_data(&mut self, data: Option<Vec<f64>>) {
        self.data = data;
        self.data_range = None;
        self.clear_histogram();
    }

    /// Show the data range or its histogram (silx `setDisplayMode`).
    pub fn set_display_mode(&mut self, mode: DisplayMode) {
        self.display_mode = mode;
    }

    /// The current display mode (silx `getDisplayMode`).
    pub fn display_mode(&self) -> DisplayMode {
        self.display_mode
    }

    /// The bins the histogram area draws: the histogram, or in
    /// [`DisplayMode::Range`] one bin over the normalized data range (silx
    /// `_updateDisplayMode`: `addHistogram([1], [xmin, xmax])`).
    fn displayed_bins(&self) -> Option<(Vec<u64>, Vec<f64>)> {
        if self.display_mode == DisplayMode::Histogram {
            let (counts, edges) = self.histogram.as_ref()?;
            return Some((counts.clone(), edges.clone()));
        }
        let (lo, hi) = match (self.data_range, self.histogram.as_ref()) {
            (Some(r), _) => range_for_norm(r, self.normalization)?,
            (None, Some((counts, edges))) => {
                let first = first_valid_bin(edges, counts.len(), self.normalization)?;
                (edges[first], *edges.last()?)
            }
            (None, None) => return None,
        };
        Some((vec![1], vec![lo, hi]))
    }

    /// The data set with [`Self::set_data`].
    pub fn data(&self) -> Option<&[f64]> {
        self.data.as_deref()
    }

    /// Fix the data range `[minimum, min_positive, maximum]` the histogram
    /// spans instead of computing it (silx `setDataRange`); `None` computes it.
    pub fn set_data_range(&mut self, range: Option<[f64; 3]>) {
        self.data_range = range;
        if !self.histogram_user_set {
            self.histogram = None;
        }
    }

    /// The range set with [`Self::set_data_range`].
    pub fn data_range(&self) -> Option<[f64; 3]> {
        self.data_range
    }

    /// The pixels the dialog works on: the data set with [`Self::set_data`],
    /// else the source's image.
    fn pixels(&self, source: &ColormapSource<'_>) -> Option<Vec<f64>> {
        self.data
            .clone()
            .or_else(|| source.pixels.map(<[f64]>::to_vec))
    }

    /// Clear any user-set or auto-computed histogram (silx `setHistogram(None)`);
    /// the dialog then re-derives it from the active image when displayed.
    pub fn clear_histogram(&mut self) {
        self.histogram = None;
        self.histogram_user_set = false;
    }

    /// The silx name of the lookup table (`"reversed gray"` included), `None`
    /// for a custom one (silx `Colormap.getName`).
    pub fn name(&self) -> Option<String> {
        self.build_colormap(0.0, 1.0).name()
    }

    /// Select the lookup table called `name` (silx `setName`); `false` when
    /// no such colormap exists.
    pub fn set_name(&mut self, name: &str) -> bool {
        let Some(named) = Colormap::from_name(name, 0.0, 1.0) else {
            return false;
        };
        self.lut = named.lut;
        self.cursor_color = named.cursor_color;
        true
    }

    /// Initialize the dialog from an existing Colormap.
    pub fn with_colormap(mut self, cmap: &Colormap) -> Self {
        self.set_colormap(cmap);
        self
    }

    /// The colormap the dialog currently describes (silx `getColormap`).
    pub fn colormap(&self) -> Colormap {
        self.build_colormap(self.vmin, self.vmax)
    }

    /// Edit `cmap` (silx `setColormap`): the dialog takes its settings and
    /// remembers them as what Reset/Cancel go back to. A lookup table that is
    /// not one of the built-in names keeps the current name.
    pub fn set_colormap(&mut self, cmap: &Colormap) {
        self.load(cmap);
        self.host = None;
        self.store_state();
    }

    /// A plot host calls this with its live colormap before each draw: show an
    /// edit made outside the dialog (silx `_applyColormap` on
    /// `Colormap.sigChanged`).
    pub(crate) fn follow(&mut self, cmap: &Colormap) {
        if self.host.as_ref().is_some_and(|c| c != cmap) {
            self.load(cmap);
            self.reloaded = true;
        }
    }

    /// Show `cmap`'s settings, leaving what Reset goes back to.
    fn load(&mut self, cmap: &Colormap) {
        self.lut = cmap.lut.clone();
        self.cursor_color = cmap.cursor_color;
        self.vmin = cmap.vmin;
        self.vmax = cmap.vmax;
        self.vmin_auto = cmap.vmin_auto;
        self.vmax_auto = cmap.vmax_auto;
        self.normalization = cmap.normalization;
        self.gamma = cmap.gamma;
        self.nan_color = cmap.nan_color;
        self.colormap = cmap.clone();
    }

    /// A host's check on every draw, closed ones included: whether the dialog
    /// is open. A draw that finds it closed ends the session, so the next open
    /// is seen as one.
    pub(crate) fn poll_open(&mut self) -> bool {
        if !self.open {
            self.was_open = false;
            self.selecting = false;
            self.selection = None;
            self.host = None;
        }
        self.open
    }

    /// Whether the dialog was opened since it last drew (silx `ColormapAction`
    /// reloads the item's colormap on `show`).
    pub(crate) fn opening(&self) -> bool {
        self.open && !self.was_open
    }

    /// Show the Colormap dialog for a plot: the plot's active image feeds the
    /// histogram and autoscale, and an edit is applied to that colormap in real time. A thin wrapper over [`Self::show_colormap`].
    pub fn show(&mut self, ctx: &egui::Context, plot: &mut Plot2D) {
        // silx `ColormapAction`: the dialog opens on the colormap the plot
        // shows (the active item's, else the plot default).
        // `ColormapAction._updateColormap`: and again when the active item
        // changes, which also changes the data.
        let item = plot.dialog_item();
        if self.opening() || item != self.item {
            self.set_colormap(&plot.dialog_colormap());
            self.item = item;
            if !self.histogram_user_set {
                self.histogram = None;
            }
        }
        let pixels = plot.dialog_item().and_then(|h| plot.colormapped_data(h));
        let mut source = ColormapSource::from_plot(plot, pixels.as_deref());
        let (x0, x1) = plot.get_graph_x_limits();
        // The rectangle scales need to know where each value is.
        source.visible_bounds = plot
            .get_graph_y_limits(crate::YAxis::Left)
            .filter(|_| source.image_width > 0 || source.points.is_some())
            .map(|(y0, y1)| (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1)));
        let mut colormap = plot.dialog_colormap();
        self.follow(&colormap);
        if self.show_colormap(ctx, &mut colormap, &source) {
            plot.set_dialog_colormap(colormap);
        }
    }

    /// Show the dialog editing `colormap` with no plot (silx `setColormap` +
    /// `setData`). Load the colormap to edit with [`Self::set_colormap`] or
    /// [`Self::with_colormap`]; an edit is written back to `colormap` and the
    /// call returns `true`. `source` supplies the data for the histogram and
    /// autoscale, and the view rectangle for "Visible Area".
    ///
    /// Escape rejects; closing the window rejects a modal dialog and accepts a
    /// non-modal one (silx `closeEvent`, Qt `QDialog`).
    pub fn show_colormap(
        &mut self,
        ctx: &egui::Context,
        colormap: &mut Colormap,
        source: &ColormapSource<'_>,
    ) -> bool {
        if !self.poll_open() {
            return false;
        }
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let embedded = ctx.embed_viewports();
        let mut changed = false;
        let mut escape = false;
        let signals =
            crate::widget::detached::show_detached(ctx, id, "Colormap Dialog", size, pos, |ui| {
                // Read before `ui`: an open popup takes the Escape.
                escape |= self.escape_pressed(ui, embedded);
                changed |= self.ui(ui, colormap, source);
            });
        if escape || (signals.close_requested && self.modal) {
            if self.reject() {
                self.write(colormap, source);
                changed = true;
            }
        } else if signals.close_requested {
            self.accept();
        }
        self.win.apply_signals(&signals, &mut self.open);
        changed
    }

    /// Whether Escape was pressed in the dialog's window.
    fn escape_pressed(&mut self, ui: &egui::Ui, embedded: bool) -> bool {
        let popup = egui::Popup::is_any_open(ui.ctx());
        let press = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if self.opening() {
            self.active = true;
        } else if !popup && let Some(Some(pos)) = press {
            self.active = ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
        }
        // A native viewport only gets its own keys.
        !popup
            && !blocked_by_modal(ui)
            && (!embedded || self.modal || self.active)
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
    }

    /// Store the current settings in the host's `colormap`.
    fn write(&mut self, colormap: &mut Colormap, source: &ColormapSource<'_>) {
        let (vmin, vmax) = self.resolve_range(source);
        self.sync_auto_bounds((vmin, vmax));
        *colormap = self.build_colormap(vmin, vmax);
        self.host = Some(colormap.clone());
    }

    /// The dialog's content, laid out in `ui` as silx's `ColormapDialog`
    /// `QWidget` (10 px margin, 6 px spacing; 352 x 499 client area): a host
    /// can embed it anywhere. [`Self::show_colormap`] draws exactly this inside
    /// its window. Edits are written back to `colormap`; returns `true` when
    /// one was.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        colormap: &mut Colormap,
        source: &ColormapSource<'_>,
    ) -> bool {
        // Refresh the auto-computed distribution histogram from the active image
        // when the dialog (re)opens or the normalization (log vs linear binning)
        // changed since it was last binned. A user-set histogram is left
        // untouched (silx prefers it). Recomputing only on these triggers avoids
        // rebinning the whole image every frame.
        let just_opened = !self.was_open;
        self.was_open = true;
        // silx `__itemChanged` DATA → `_invalidateData`.
        let new_data =
            std::mem::replace(&mut self.source_revision, source.revision) != source.revision;
        let mut data_changed = just_opened | new_data | std::mem::take(&mut self.reloaded);
        if !self.histogram_user_set {
            if just_opened || new_data {
                self.histogram = None;
            }
            if self.histogram.is_none() || self.histogram_norm != Some(self.normalization) {
                // silx computes the histogram over the normalization's data
                // range first (`_computeNormalizedHistogram` →
                // `computeHistogram(data, scale=norm, dataRange)`), then bins
                // log-uniformly only for LOG.
                let log = self.normalization == Normalization::Log;
                let pixels = self.pixels(source);
                self.no_real_data = pixels.as_ref().is_some_and(|px| has_no_real_value(px));
                self.histogram = pixels.and_then(|px| {
                    let range = range_for_norm(
                        self.data_range.unwrap_or_else(|| compute_data_range(&px)),
                        self.normalization,
                    )?;
                    compute_histogram(&px, Some(range), log)
                });
                self.histogram_norm = Some(self.normalization);
                data_changed = true;
            }
        }
        if data_changed {
            let resolved = self.resolve_range(source);
            self.sync_auto_bounds(resolved);
        }
        if just_opened {
            self.store_state();
        }

        let mut changed = false;
        let mut scale_visible = false;
        // Focused once every widget is drawn, so none sees this frame's Enter.
        let mut next_focus = None;

        // `QFormLayout` margin.
        egui::Frame::new().inner_margin(10.0).show(ui, |ui| {
            crate::widget::palette::qwidget_defaults(ui);
            // Form rows (silx ColormapDialog is a QFormLayout): fixed
            // label column, combos stretching to the dialog width.
            const LABEL_W: f32 = 84.0;
            // `QFormLayout` spacing.
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            if self.no_real_data {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Image data does not contain any real value",
                );
            }
            // silx `_applyColormap`: every editing control follows
            // `colormap.isEditable()`.
            let editable = self.colormap.editable;
            let mut edits: Vec<(Bound, f64)> = Vec::new();
            // Left edge of the autoscale-mode combo: the percentile
            // widget below starts there.
            let mut mode_left = 0.0;
            let mut entered = None;
            ui.fusion_enabled_ui(editable, |ui| {
                crate::widget::form::row(ui, LABEL_W, "Colormap:", |ui, _| {
                    let current = self.name();
                    let mut picked = None;
                    let lut_icon = |ui: &egui::Ui, name: Option<&str>| {
                        let colormap = name
                            .and_then(|n| Colormap::from_name(n, 0.0, 1.0))
                            .unwrap_or_else(|| self.build_colormap(0.0, 1.0));
                        icons::lut_icon(ui, name.unwrap_or("custom"), &colormap.n_colors(32))
                    };
                    let width = ui.available_width();
                    icons::fusion_combo(
                        ui,
                        "cmap_name",
                        Some(width),
                        Some(lut_icon(ui, current.as_deref()).into()),
                        &colormap_choice_label(current.as_deref()),
                        |ui| {
                            let preferred = crate::core::colormap::preferred_colormaps();
                            for name in colormap_choices(preferred, current.as_deref()) {
                                let selected = current.as_deref() == Some(name.as_str());
                                let entry = egui::Button::image_and_text(
                                    lut_icon(ui, Some(&name)),
                                    colormap_choice_label(Some(&name)),
                                )
                                .selected(selected);
                                if ui.add(entry).clicked() && !selected {
                                    picked = Some(name);
                                }
                            }
                        },
                    );
                    if let Some(name) = picked
                        && self.set_name(&name)
                    {
                        changed = true;
                    }
                });

                crate::widget::form::row(ui, LABEL_W, "Normalization:", |ui, _| {
                    let prev_norm = self.normalization;
                    let width = ui.available_width();
                    icons::fusion_combo(
                        ui,
                        "cmap_norm",
                        Some(width),
                        Some(icons::ComboIcon::Named(normalization_icon(
                            self.normalization,
                        ))),
                        normalization_label(self.normalization),
                        |ui| {
                            for (norm, label) in NORMALIZATIONS {
                                let entry = match icons::combo_icon(ui, normalization_icon(norm)) {
                                    Some(image) => egui::Button::image_and_text(image, label),
                                    None => egui::Button::new(label),
                                };
                                if ui.add(entry.selected(self.normalization == norm)).clicked() {
                                    self.normalization = norm;
                                }
                            }
                        },
                    );
                    if self.normalization != prev_norm {
                        changed = true;
                    }
                });

                // silx `_gammaSpinBox`: always listed, enabled for Gamma only.
                crate::widget::form::row(ui, LABEL_W, "Gamma:", |ui, caption| {
                    let prev = self.gamma;
                    ui.fusion_enabled_ui(self.normalization == Normalization::Gamma, |ui| {
                        // silx _gammaSpinBox: setDecimals(4),
                        // setRange(0.01, 100.0) (ColormapDialog.py:945-951).
                        // silx stretches it to 242 px.
                        crate::widget::form::spin_box_by_width(
                            ui,
                            &mut self.gamma,
                            &crate::widget::form::SpinSpec {
                                range: GAMMA_RANGE.0..=GAMMA_RANGE.1,
                                decimals: Some(4),
                                step: gamma_step,
                                caption,
                                tooltip: "Gamma correction exponent",
                                up_label: "Increase gamma",
                                down_label: "Decrease gamma",
                            },
                            242.0,
                        );
                    });
                    if self.gamma != prev {
                        changed = true;
                    }
                });

                // NaN color picker (silx Colormap.setNaNColor): the RGBA shown
                // for Not-A-Number samples, unmultiplied as `Colormap::nan_color`.
                crate::widget::form::row(ui, LABEL_W, "NaN color:", |ui, _| {
                    if self.nan_picker.to_srgba_unmultiplied() != self.nan_color {
                        let [r, g, b, a] = self.nan_color;
                        let linear = egui::ecolor::linear_f32_from_gamma_u8;
                        self.nan_picker = egui::ecolor::Hsva::from_rgba_unmultiplied(
                            linear(r),
                            linear(g),
                            linear(b),
                            f32::from(a) / 255.0,
                        );
                    }
                    egui::color_picker::color_edit_button_hsva(
                        ui,
                        &mut self.nan_picker,
                        egui::color_picker::Alpha::OnlyBlend,
                    );
                    let picked = self.nan_picker.to_srgba_unmultiplied();
                    if picked != self.nan_color {
                        self.nan_color = picked;
                        changed = true;
                    }
                });
            });

            let (shown_min, shown_max) = self.shown_range(source);

            // silx's first spacer row, above the histogram (kept when the
            // histogram is hidden).
            crate::widget::form::spacer_row(ui);
            // The data range or histogram behind the colormap range (silx
            // `_ColormapHistogram`), drawn with or without data.
            // silx `_plotToolbar`: a vertical toolbar of two exclusive
            // 8 px icon actions at the left of the histogram plot,
            // 2 px apart (`plotBoxLayout.setSpacing(2)`).
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // The 16 px buttons sit centred, 2 px in, in the 20 px column.
                ui.allocate_ui_with_layout(
                    egui::vec2(20.0, 0.0),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(20.0);
                        // QToolBar: PM_ToolBarItemMargin above the buttons,
                        // PM_ToolBarItemSpacing between them.
                        ui.add_space(2.0);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for (mode, icon, tooltip) in [
                            (
                                DisplayMode::Range,
                                "colormap-range",
                                "Display the data range within the colormap range. \
                                 A fast data processing have to be done.",
                            ),
                            (
                                DisplayMode::Histogram,
                                "colormap-histogram",
                                "Display the data histogram within the colormap range. \
                                 A slow data processing have to be done. ",
                            ),
                        ] {
                            let checked = self.display_mode == mode;
                            if icons::icon_button_sized(ui, icon, 8.0, checked, true, tooltip)
                                .clicked()
                            {
                                self.display_mode = mode;
                            }
                        }
                    },
                );
                changed |= self.draw_histogram_panel(ui, (shown_min, shown_max));
            });

            ui.fusion_enabled_ui(editable, |ui| {
                // silx range row: "Min" and "Max" captions over their
                // `_BoundaryWidget`s, side by side. Each bound has its own
                // toggle and a value field that is disabled while that bound
                // autoscales, so "pin vmax, let vmin track the data" and its
                // inverse are representable.
                // The `QGridLayout` columns stretch 1:2:1:2:1 but each field
                // holds its 140 px minimum, so the rest splits into three
                // equal gap columns; the 6 px spacing between its five columns
                // adds to each field's side, so the middle gap has it twice.
                const FIELD_W: f32 = 140.0;
                const COLUMN_SPACING: f32 = 6.0;
                let column =
                    ((ui.available_width() - 2.0 * FIELD_W - 4.0 * COLUMN_SPACING) / 3.0).max(0.0);
                let edge_gap = column + COLUMN_SPACING;
                let middle_gap = column + 2.0 * COLUMN_SPACING;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(edge_gap);
                    for bound in [Bound::Min, Bound::Max] {
                        let (caption, auto, value) = if bound == Bound::Min {
                            ("Min", &mut self.vmin_auto, shown_min)
                        } else {
                            ("Max", &mut self.vmax_auto, shown_max)
                        };
                        ui.add_space(if bound == Bound::Max { middle_gap } else { 0.0 });
                        ui.allocate_ui_with_layout(
                            egui::vec2(FIELD_W, 0.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                // silx `miniFont`: `setPixelSize(8)`.
                                ui.label(egui::RichText::new(caption).size(8.0));
                                ui.spacing_mut().interact_size.y = 25.0;
                                let (edited, field) = bound_field(ui, bound, *auto, value, FIELD_W);
                                // silx `keyPressEvent`: Enter goes from Min to
                                // Max, and on to Close.
                                if field.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    entered = Some(bound);
                                }
                                if bound == Bound::Max && entered == Some(Bound::Min) && !*auto {
                                    next_focus = Some(field.id);
                                }
                                if let Some(edited) = edited {
                                    edits.push((bound, edited));
                                }
                                // silx `_BoundaryWidget._autoToggleAction`: a leading
                                // scale-auto / scale-fixed icon inside the frame.
                                let icon = if *auto { "scale-auto" } else { "scale-fixed" };
                                let toggle = bound_toggle(ui, bound, field.rect, icon);
                                if toggle.clicked() {
                                    *auto = !*auto;
                                    changed = true;
                                }
                            },
                        );
                    }
                });
                for (bound, value) in edits.drain(..) {
                    self.edit_bound(bound, value);
                    changed = true;
                }

                // silx's second spacer row, under the bound frames.
                crate::widget::form::spacer_row(ui);
                // silx "Scale:" row: the `_AutoScaleButton`, checked when both
                // bounds autoscale, beside the autoscale mode combo; the
                // percentile slider below is enabled for Percentile only.
                crate::widget::form::row_top(ui, LABEL_W, "Scale:", |ui, _| {
                    let both = self.vmin_auto && self.vmax_auto;
                    if icons::push_button(ui, "Autoscale", None, both, false)
                        .on_hover_text("Enable/disable the autoscale for both min and max")
                        .clicked()
                    {
                        self.set_all_auto(!both);
                        changed = true;
                    }
                    let prev_mode = self.colormap.autoscale_mode;
                    let origin = ui.cursor().min;
                    let width = ui.available_width();
                    icons::fusion_combo(
                        ui,
                        "cmap_autoscale_mode",
                        Some(width),
                        None,
                        self.colormap.autoscale_mode.label(),
                        |ui| {
                            for mode in AutoscaleMode::ALL {
                                ui.selectable_value(
                                    &mut self.colormap.autoscale_mode,
                                    mode,
                                    mode.label(),
                                );
                            }
                        },
                    );
                    let cell = egui::Rect::from_min_max(
                        origin,
                        egui::pos2(origin.x + width, ui.min_rect().bottom()),
                    );
                    ui.interact(
                        cell,
                        ui.scope_id().with("autoscale_mode_tip"),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(autoscale_mode_tooltip(self.colormap.autoscale_mode));
                    mode_left = cell.left();
                    if self.colormap.autoscale_mode != prev_mode {
                        changed = true;
                    }
                });
            });
            // silx `ColormapPercentilesWidget`: a slider with tracking
            // off and tick marks below, beside a `QSpinBox` holding the
            // same saturation; the colormap follows on release.
            ui.fusion_enabled_ui(
                self.colormap.autoscale_mode == AutoscaleMode::Percentile,
                |ui| {
                    // silx's percentile widget: 9 px layout margins around
                    // its tallest item, the 26 px spin box, so 44 px high; the
                    // slider and spin box sit inside those margins on both sides.
                    ui.horizontal_top(|ui| {
                        ui.add_space(mode_left - ui.cursor().left());
                        let mut saturation = self.saturation_drag.unwrap_or(self.saturation());
                        let spec = |caption| crate::widget::form::SpinSpec {
                            range: 0..=100,
                            decimals: None,
                            step: |v: u8, up| {
                                if up {
                                    v.saturating_add(1)
                                } else {
                                    v.saturating_sub(1)
                                }
                            },
                            caption,
                            tooltip: "Percentile",
                            up_label: "Increase percentile",
                            down_label: "Decrease percentile",
                        };
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        let spin_width =
                            crate::widget::form::spin_box_width(ui.ctx(), &font, "0", "100");
                        let slider_width = (ui.available_width()
                            - 2.0 * PERCENTILE_MARGIN
                            - spin_width
                            - ui.spacing().item_spacing.x)
                            .max(50.0);
                        ui.add_space(PERCENTILE_MARGIN);
                        let slider = ui
                            .vertical(|ui| {
                                ui.set_min_height(PERCENTILE_WIDGET_HEIGHT);
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add_space(12.0);
                                let mut value = saturation;
                                let slider = ui.add(
                                    FusionSlider::new(&mut value, 0..=100)
                                        .ticks_below(10.0)
                                        .length(slider_width)
                                        .name("Percentile slider"),
                                );
                                saturation = value;
                                slider
                            })
                            .inner;
                        // silx `ColormapPercentilesWidget._spinBox`: a QSpinBox.
                        let spin = ui
                            .vertical(|ui| {
                                ui.add_space(PERCENTILE_MARGIN);
                                ui.horizontal(|ui| {
                                    crate::widget::form::spin_box_by_width(
                                        ui,
                                        &mut saturation,
                                        &spec(slider.id),
                                        spin_width,
                                    )
                                })
                                .inner
                            })
                            .inner;
                        if slider.dragged() {
                            self.saturation_drag = Some(saturation);
                        } else {
                            let released = self.saturation_drag.take().is_some();
                            if (released || slider.changed() || spin.changed())
                                && saturation != self.saturation()
                            {
                                self.set_saturation(saturation);
                                changed = true;
                            }
                        }
                    });
                },
            );

            // "Fixed scale on:" (silx `_visibleAreaButton` /
            // `_selectedAreaButton`, ColormapDialog.py:1009-1028), shown
            // only with an item to scale to (`_syncScaleToButtonsEnabled`);
            // the `QFormLayout` label stays whatever the buttons do.
            let scale_to = source.visible_bounds.is_some()
                && source.pixels.is_some()
                && self.colormap.editable;
            // A `QLabel` row of 17 px (its hint) when the buttons are hidden.
            ui.scope(|ui| {
                ui.spacing_mut().interact_size.y = 17.0;
                ui.horizontal(|ui| {
                    // A `QLabel`: its text line starts at the row top, where
                    // `ui.label` centres the glyphs in the row.
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let color = ui.visuals().text_color();
                    let galley = ui.painter().layout_no_wrap(
                        "Fixed scale on:".to_owned(),
                        font.clone(),
                        color,
                    );
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(
                            galley.size().x,
                            crate::widget::qt_font_metrics::height(ui.ctx(), &font),
                        ),
                        egui::Sense::hover(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Label, true, "Fixed scale on:")
                    });
                    let shift = crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
                    ui.painter()
                        .galley(egui::pos2(rect.min.x, rect.min.y + shift), galley, color);
                    if scale_to {
                        if icons::push_button(ui, "Visible Area", None, false, false).clicked() {
                            scale_visible = true;
                        }
                        let label = if self.selecting {
                            "Draw Area..."
                        } else {
                            "Selection"
                        };
                        if icons::push_button(
                            ui,
                            label,
                            Some("add-shape-rectangle"),
                            self.selecting,
                            false,
                        )
                        .clicked()
                        {
                            self.selecting = !self.selecting;
                        }
                    }
                });
            });
            if !scale_to {
                self.selecting = false;
            }

            ui.horizontal(|ui| {
                if self.modal {
                    if icons::push_button(ui, "OK", None, false, false).clicked() {
                        self.accept();
                    }
                    if icons::push_button(ui, "Cancel", None, false, false).clicked() {
                        changed |= self.reject();
                    }
                } else {
                    // silx `QDialogButtonBox(Close | Reset)`: Reset then
                    // Close, each with its icon; Close is the default
                    // button (`setDefault(True)`), so it takes the focus
                    // when the dialog opens and Enter presses it.
                    let modified = self.is_modified();
                    let button =
                        |ui: &mut egui::Ui, icon: &'static str, text: &str, default: bool| {
                            icons::push_button(ui, text, Some(icon), false, default)
                        };
                    ui.fusion_enabled_ui(modified && self.colormap.editable, |ui| {
                        if button(ui, "dialog-reset", "Reset", false).clicked() {
                            changed |= self.reset();
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close = button(ui, "dialog-close", "Close", true);
                        if entered == Some(Bound::Max) {
                            next_focus = Some(close.id);
                        }
                        if just_opened {
                            close.request_focus();
                        }
                        if close.clicked() {
                            self.accept();
                        }
                    });
                }
            });
        });

        if let Some(id) = next_focus {
            ui.memory_mut(|m| m.request_focus(id));
        }

        let visible = source
            .visible_bounds
            .filter(|&(x0, x1, y0, y1)| scale_visible && x0 != x1 && y0 != y1);
        if let Some(bounds) = self.selection.take().or(visible) {
            changed |= self.scale_to_source_bounds(source, bounds);
        }

        if changed {
            self.write(colormap, source);
        } else {
            self.host = Some(colormap.clone());
        }
        changed
    }

    /// The autoscale `(vmin, vmax)` this dialog applies over `pixels` for its
    /// current mode, percentiles, and normalization (silx `Colormap` autoscale
    /// via the `ColormapDialog`-fed histogram; the range dispatches per
    /// normalizer — `_computeAutoscaleRange`, colors.py:682-692, so e.g. a log
    /// dialog autoscales to `(min positive, max)`). Split out so the
    /// mode/percentile/normalization selection is testable without a
    /// GPU-backed [`Plot2D`]; [`Self::apply`] feeds it the active image's raw
    /// pixels.
    pub(crate) fn autoscale_range(&self, pixels: &[f64]) -> (f64, f64) {
        self.colormap.autoscale_mode.range(
            self.normalization,
            pixels,
            self.colormap.autoscale_percentiles,
        )
    }

    /// The autoscale `(vmin, vmax)` for the active image — the single data source
    /// shared by the autoscale path and the per-side invalid-bound repair (R2-41,
    /// silx `getColormapRange`'s `normalizer.autoscale`). Autoscales from the raw
    /// scalar pixels so every mode uses the data distribution — MinMax, Stddev3
    /// (mean ± 3·std clamped to the data range), and Percentile (the dialog's
    /// percentile pair) all via the shared `AutoscaleMode::range` (silx
    /// ColormapDialog's setHistogram-fed autoscale, ColormapDialog.py:240-280).
    /// Falls back to the aggregated image stats min/max (== MinMax) when the
    /// active item has no retained scalar pixels (e.g. an RGBA image), and to
    /// `[0, 1]` when there is no image at all.
    fn autoscale_from_source(&self, source: &ColormapSource<'_>) -> (f64, f64) {
        if let Some(pixels) = self.pixels(source) {
            self.autoscale_range(&pixels)
        } else {
            source
                .stats_range
                .unwrap_or_else(|| self.normalization.default_autoscale_range())
        }
    }

    /// Resolve the effective `(vmin, vmax)` per bound — silx `getColormapRange`
    /// (colors.py:711-750). A bound is data-driven when the user set it to
    /// autoscale ([`Self::vmin_auto`] / [`Self::vmax_auto`], silx `vmin/vmax is
    /// None`) OR when its pinned value is invalid under the current normalization
    /// (e.g. `vmin <= 0` under Log — silx repairs *that side only* rather than
    /// collapsing the render, where `cmap_one_over_range == 0` maps everything to
    /// the low color). A pinned, valid bound is kept. This one uniform per-bound
    /// rule replaces the former all-or-nothing autoscale/explicit split, so
    /// "pin vmax, let vmin track" resolves correctly. The data range is fetched
    /// once and only when some bound needs it; [`Self::resolve_bounds`] then
    /// applies the per-bound clamp (an auto/invalid bound takes the data value
    /// clamped against the pinned opposite; a valid pinned bound is kept).
    fn resolve_range(&self, source: &ColormapSource<'_>) -> (f64, f64) {
        let norm = self.normalization;
        let vmin_needs_data = self.vmin_auto || !norm.is_valid_autoscale_value(self.vmin);
        let vmax_needs_data = self.vmax_auto || !norm.is_valid_autoscale_value(self.vmax);
        if !vmin_needs_data && !vmax_needs_data {
            return (self.vmin, self.vmax);
        }
        let (fmin, fmax) = self.autoscale_from_source(source);
        self.resolve_bounds(fmin, fmax)
    }

    /// The per-bound resolution given the data-driven fallback `(fmin, fmax)` —
    /// silx `_getColormapRange`'s tail (colors.py:711-748). A bound is "auto" in
    /// silx's `None` sense when the user set it to autoscale ([`Self::vmin_auto`]
    /// / [`Self::vmax_auto`]) OR its pinned value is invalid under the
    /// normalization (silx switches an invalid pinned bound to autoscale,
    /// colors.py:711-720). The auto side takes the data bound, clamped against
    /// the *pinned* opposite so the result always satisfies `vmin <= vmax`:
    /// `vmin2 = min(fmin, vmax)` when vmin is auto (colors.py:740-741) and
    /// `vmax2 = max(fmax, vmin2)` when vmax is auto (colors.py:745-746, silx's
    /// "handle max <= 0 for log scale" clamp). A pinned, valid bound is kept.
    ///
    /// This one per-bound rule is the sole owner of the ordering clamp. The
    /// former split — fill the auto side with the raw data bound, then clamp
    /// only *invalid* pins — left a genuinely-auto valid bound on the wrong side
    /// of a pinned opposite unclamped, inverting the range and collapsing the
    /// render (R3-6). Pure (the GPU-touching data fetch lives in
    /// [`Self::resolve_range`]), so the mixed pin/auto/invalid combinations are
    /// unit-testable.
    fn resolve_bounds(&self, fmin: f64, fmax: f64) -> (f64, f64) {
        let norm = self.normalization;
        let vmin_auto = self.vmin_auto || !norm.is_valid_autoscale_value(self.vmin);
        let vmax_auto = self.vmax_auto || !norm.is_valid_autoscale_value(self.vmax);
        let vmin2 = if vmin_auto {
            if vmax_auto { fmin } else { fmin.min(self.vmax) }
        } else {
            self.vmin
        };
        let vmax2 = if vmax_auto {
            fmax.max(vmin2)
        } else {
            self.vmax
        };
        (vmin2, vmax2)
    }

    /// Make an autoscaling bound hold the value it resolves to, so the field
    /// shows it and un-checking Auto pins it (silx `_updateWidgetRange` /
    /// `_minAutoscaleUpdated`).
    fn sync_auto_bounds(&mut self, (vmin, vmax): (f64, f64)) {
        if self.vmin_auto {
            self.vmin = vmin;
        }
        if self.vmax_auto {
            self.vmax = vmax;
        }
    }

    /// The range the fields and markers show: a pinned bound the
    /// normalization cannot take shows what it resolves to (silx
    /// `_updateWidgetRange`). The pinned value itself is kept.
    fn shown_range(&self, source: &ColormapSource<'_>) -> (f64, f64) {
        let invalid = |auto: bool, v: f64| !auto && !self.normalization.is_valid_autoscale_value(v);
        if invalid(self.vmin_auto, self.vmin) || invalid(self.vmax_auto, self.vmax) {
            self.resolve_range(source)
        } else {
            (self.vmin, self.vmax)
        }
    }

    /// Re-calculate the dialog's colormap over `source` and store it in
    /// `colormap`.
    pub fn apply(&self, colormap: &mut Colormap, source: &ColormapSource<'_>) {
        let (final_vmin, final_vmax) = self.resolve_range(source);
        *colormap = self.build_colormap(final_vmin, final_vmax);
    }

    /// Build the [`Colormap`] for the dialog's current settings over
    /// `[vmin, vmax]`, carrying the chosen name, normalization, gamma, NaN color
    /// (silx `Colormap` with `setNaNColor`), and the per-bound autoscale flags so
    /// the applied colormap round-trips through [`Self::with_colormap`] and can
    /// re-track data downstream (silx `Colormap(vmin=None, …)`). The concrete
    /// `[vmin, vmax]` is the range resolved this apply. Pure so the colormap
    /// wiring is testable without a GPU-backed [`Plot2D`]; [`Self::apply`]
    /// computes the effective range and delegates here.
    fn build_colormap(&self, vmin: f64, vmax: f64) -> Colormap {
        let mut cmap = Colormap::new(ColormapName::Gray, vmin, vmax);
        cmap.lut = self.lut.clone();
        cmap.cursor_color = self.cursor_color;
        let mut cmap = cmap
            .with_normalization(self.normalization)
            .with_gamma(self.gamma)
            .with_nan_color(self.nan_color);
        cmap.vmin_auto = self.vmin_auto;
        cmap.vmax_auto = self.vmax_auto;
        cmap.autoscale_mode = self.colormap.autoscale_mode;
        cmap.autoscale_percentiles = self.colormap.autoscale_percentiles;
        cmap.editable = self.colormap.editable;
        cmap
    }

    /// Draw the data-distribution histogram as silx `_ColormapHistogram` does:
    /// a [`Plot`] with the normalized gray bars, the colormap strip under them
    /// and the Min / Gamma / Max markers, which the plot's own interaction
    /// drags. Returns whether a marker moved the colormap.
    fn draw_histogram_panel(&mut self, ui: &mut egui::Ui, range: (f64, f64)) -> bool {
        // silx clips leading bins whose lower edge is invalid under the
        // current normalization before displaying (a user-set histogram can
        // carry log/sqrt-invalid bins; the auto-computed one is already
        // range-clipped, so its first valid bin is 0). With no data, or no
        // valid bin, the range is drawn alone.
        let (counts, edges) = self
            .displayed_bins()
            .filter(|(counts, edges)| !counts.is_empty() && edges.len() == counts.len() + 1)
            .and_then(|(mut counts, mut edges)| {
                let first = first_valid_bin(&edges, counts.len(), self.normalization)?;
                Some((counts.split_off(first), edges.split_off(first)))
            })
            .unwrap_or_default();
        let bars = histogram_bar_triangles(&counts, &edges);
        let outlined = bars.is_some();
        let refit = self.dragging.is_none();
        self.fill_histogram_plot(bars, &edges, range, refit);
        if let Some(area) = self.histogram_area.filter(|_| outlined) {
            let t = self.histogram_plot.transform(area);
            let ppp = ui.ctx().pixels_per_point();
            self.histogram_plot
                .triangles
                .extend(histogram_outline_triangles(&counts, &edges, &t, ppp));
        }

        let response = ui
            .allocate_ui(egui::vec2(ui.available_width(), 200.0), |ui| {
                PlotView::new().show_with_interaction(
                    ui,
                    &mut self.histogram_plot,
                    PlotInteractionMode::Select,
                )
            })
            .inner;
        // The strip and the outline are sized from the area of the last frame.
        if self.histogram_area != Some(response.transform.area) {
            self.histogram_area = Some(response.transform.area);
            ui.ctx().request_repaint();
        }

        // A mesh quad, not `rect_filled`: that one feathers a 1 px rect to a blend.
        let mut ticks = egui::Mesh::default();
        for y in histogram_left_ticks(&response.transform) {
            let min = egui::pos2(response.transform.area.left().round(), y);
            ticks.add_colored_rect(
                egui::Rect::from_min_size(min, egui::vec2(1.0, 1.0)),
                egui::Color32::from_gray(127),
            );
        }
        ui.painter().add(egui::Shape::mesh(ticks));

        let bound_of = |handle| {
            HISTOGRAM_MARKERS
                .iter()
                .find(|(h, _)| *h == handle)
                .map(|(_, bound)| *bound)
        };
        let mut changed = false;
        if let Some(handle) = response.marker_drag_started {
            self.dragging = bound_of(handle);
        }
        if let Some(handle) = response.marker_moved
            && let Some(bound) = bound_of(handle)
            && let Some(index) = self
                .histogram_plot
                .marker_handles
                .iter()
                .position(|&h| h == handle)
        {
            self.drag_bound(bound, self.histogram_plot.markers[index].position().0);
            changed = true;
        }
        if response.marker_drag_finished.is_some() {
            self.dragging = None;
        }
        changed
    }

    /// Put the bars, the strip, the markers and the silx view settings into
    /// [`Self::histogram_plot`]; `refit` frames the view on them (silx
    /// `resetZoom`, done when the plot content changes and after a drag).
    fn fill_histogram_plot(
        &mut self,
        bars: Option<Triangles>,
        edges: &[f64],
        (vmin, vmax): (f64, f64),
        refit: bool,
    ) {
        let norm = self.normalization;
        let plot = &mut self.histogram_plot;
        plot.set_axes_displayed(false);
        plot.set_data_margins(HISTOGRAM_MARGINS);
        plot.x_label = Some("Data Values".to_owned());
        plot.set_x_scale(histogram_axis_scale(norm));

        plot.triangles = bars.into_iter().collect();
        plot.triangles.extend(histogram_strip_triangles(
            &self.lut,
            norm,
            self.gamma,
            vmin,
            vmax,
            self.histogram_area
                .map_or(200.0, |a| f64::from(a.height()).max(1.0)),
        ));

        // Min / Max / Gamma markers, blue and labelled as silx `addXMarker`;
        // a position the axis cannot show (log axis, <= 0) has none.
        let gamma_pos =
            (norm == Normalization::Gamma).then(|| gamma_marker_position(vmin, vmax, self.gamma));
        plot.set_overlay_mirror(Vec::new(), Vec::new(), Vec::new());
        for (handle, bound) in HISTOGRAM_MARKERS {
            let pos = match bound {
                Bound::Min => Some(vmin),
                Bound::Max => Some(vmax),
                Bound::Gamma => gamma_pos,
            };
            let Some(x) = pos.filter(|&x| x.is_finite() && (norm != Normalization::Log || x > 0.0))
            else {
                continue;
            };
            let mut marker = Marker::vline(x);
            marker.color = egui::Color32::BLUE.into();
            marker.text = Some(histogram_marker_label(bound).to_owned());
            marker.is_draggable = bound == Bound::Gamma || self.colormap.editable;
            marker.constraint = histogram_marker_constraint(bound, vmin, vmax);
            let index = plot.add_marker(marker);
            debug_assert_eq!(index, plot.marker_handles.len());
            plot.marker_handles.push(handle);
        }

        if refit {
            let (dmin, dmax) = match edges {
                [first, .., last] => (*first, *last),
                _ => (vmin, vmax),
            };
            let (lo, hi) = histogram_view_range(dmin, dmax, vmin, vmax, norm);
            plot.force_reset_zoom_to_data_range(DataRange {
                x: Some((lo, hi)),
                y: Some((HISTOGRAM_Y_MIN, 1.0)),
                y2: None,
            });
        }
    }
}

/// silx `_plotMin/Max/GammaMarkerConstraint`: Min cannot pass `vmax`, Max
/// cannot pass `vmin`, Gamma stays inside `[vmin, vmax]`.
fn histogram_marker_constraint(bound: Bound, vmin: f64, vmax: f64) -> MarkerConstraint {
    MarkerConstraint::Custom(MarkerFilter::new(move |x, y| {
        let x = match bound {
            Bound::Min => x.min(vmax),
            Bound::Max => x.max(vmin),
            Bound::Gamma => x.max(vmin).min(vmax),
        };
        (x, y)
    }))
}

/// The names the colormap combo lists (silx `ColormapNameComboBox`): the
/// preferred colormaps in order, then the current one when it is not among
/// them (`_setCurrentName`).
fn colormap_choices(mut names: Vec<String>, current: Option<&str>) -> Vec<String> {
    if let Some(current) = current
        && !names.iter().any(|n| n == current)
    {
        names.push(current.to_owned());
    }
    names
}

/// Combo label of a colormap name: `str.title()`, or `"Custom"` for a lookup
/// table without a name (`_setCurrentLut`).
fn colormap_choice_label(name: Option<&str>) -> String {
    name.map_or_else(
        || "Custom".to_owned(),
        crate::widget::scene_param_tree::py_title,
    )
}

/// The X extent of the histogram plot: the data range widened to the displayable
/// colormap bounds (silx `_bound` over `_getDisplayableRange`), so a marker
/// outside the histogram stays visible.
fn histogram_view_range(
    dmin: f64,
    dmax: f64,
    vmin: f64,
    vmax: f64,
    norm: Normalization,
) -> (f64, f64) {
    let displayable = |v: f64| v.is_finite() && (norm != Normalization::Log || v > 0.0);
    let (mut lo, mut hi) = (dmin, dmax);
    for v in [vmin, vmax] {
        if displayable(v) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    (lo, hi)
}

/// Data margins of the histogram plot (silx `setDataMargins(0.125, 0.125, 0.01,
/// 0.01)`).
const HISTOGRAM_MARGINS: DataMargins = DataMargins {
    x_min: 0.125,
    x_max: 0.125,
    y_min: 0.01,
    y_max: 0.01,
};

/// Lower Y bound of the histogram plot: the strip sits between it and 0 (silx
/// `_bound`, `-0.1..1`).
const HISTOGRAM_Y_MIN: f64 = -0.1;

/// Y span of the fitted histogram plot: `-0.1..1` plus the 0.01 data margin each side.
const HISTOGRAM_Y_SPAN: f64 = (1.0 - HISTOGRAM_Y_MIN) * 1.02;

/// Marker handle of each bound in the histogram plot, in draw order.
const HISTOGRAM_MARKERS: [(ItemHandle, Bound); 3] =
    [(1, Bound::Min), (2, Bound::Gamma), (3, Bound::Max)];

/// The histogram X axis is logarithmic only under the Log normalization (silx
/// `_updateDisplayMode`); the other normalizations show on a linear axis.
fn histogram_axis_scale(norm: Normalization) -> Scale {
    if norm == Normalization::Log {
        Scale::Log10
    } else {
        Scale::Linear
    }
}

/// Text of a histogram marker, silx `addXMarker(text="Min" | "\nGamma" |
/// "\n\nMax")`: the leading newlines stack the three labels on their own rows.
fn histogram_marker_label(bound: Bound) -> &'static str {
    match bound {
        Bound::Min => "Min",
        Bound::Gamma => "\nGamma",
        Bound::Max => "\n\nMax",
    }
}

/// silx `addHistogram(color="gray")`.
const HISTOGRAM_COLOR: egui::Color32 = egui::Color32::from_rgb(160, 160, 164);

/// The 1 pt line silx strokes around the filled histogram (a `Histogram` is a
/// curve, items/histogram.py:129, 191) as matplotlib draws it at its 100 dpi:
/// projecting caps, antialiased, and, up to 1024 vertices, snapped to pixel
/// centres. One quad per device pixel, its alpha the pixel's coverage.
fn histogram_outline_triangles(
    counts: &[u64],
    edges: &[f64],
    t: &Transform,
    ppp: f32,
) -> Option<Triangles> {
    const HALF_WIDTH: f32 = 100.0 / 72.0 / 2.0;
    let maxc = counts.iter().copied().max().filter(|&m| m > 0)?;
    let snap = counts.len() * 2 <= 1024;
    let vertex = |x: f64, y: f64| {
        let p = (t.data_to_pixel(x, y).to_vec2() * ppp).to_pos2();
        if snap {
            egui::pos2((p.x + 0.5).floor() + 0.5, (p.y + 0.5).floor() + 0.5)
        } else {
            p
        }
    };
    let path: Vec<egui::Pos2> = counts
        .iter()
        .zip(edges.windows(2))
        .flat_map(|(&c, e)| {
            let h = c as f64 / maxc as f64;
            [vertex(e[0], h), vertex(e[1], h)]
        })
        .collect();
    let overlap =
        |pixel: i32, lo: f32, hi: f32| (hi.min(pixel as f32 + 1.0) - lo.max(pixel as f32)).max(0.0);
    let mut coverage = std::collections::BTreeMap::<(i32, i32), f32>::new();
    for s in path.windows(2) {
        let reach = egui::Vec2::splat(HALF_WIDTH);
        let (lo, hi) = (s[0].min(s[1]) - reach, s[0].max(s[1]) + reach);
        for y in lo.y.floor() as i32..hi.y.ceil() as i32 {
            for x in lo.x.floor() as i32..hi.x.ceil() as i32 {
                let c = overlap(x, lo.x, hi.x) * overlap(y, lo.y, hi.y);
                let pixel = coverage.entry((x, y)).or_default();
                *pixel = pixel.max(c);
            }
        }
    }
    let (mut x, mut y, mut colors, mut indices) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((px, py), c) in coverage {
        let n = x.len() as u32;
        for (dx, dy) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
            let corner = egui::pos2((px + dx) as f32 / ppp, (py + dy) as f32 / ppp);
            let (cx, cy) = t.pixel_to_data(corner);
            x.push(cx);
            y.push(cy);
        }
        let [r, g, b, _] = HISTOGRAM_COLOR.to_array();
        let alpha = (255.0 * c).round() as u8;
        colors.extend([egui::Color32::from_rgba_unmultiplied(r, g, b, alpha); 4]);
        indices.extend([[n, n + 1, n + 2], [n, n + 2, n + 3]]);
    }
    Some(Triangles::new(x, y, indices, colors))
}

/// The gray bars, one rectangle per non-empty bin, as heights normalized to the
/// largest count (silx `histogram / nanmax(histogram)`). `None` for a
/// degenerate histogram: zero-width edges or no counts.
fn histogram_bar_triangles(counts: &[u64], edges: &[f64]) -> Option<Triangles> {
    let maxc = counts.iter().copied().max().filter(|&m| m > 0)?;
    if edges.last()? - edges.first()? <= 0.0 {
        return None;
    }
    let (mut x, mut y, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for (i, &c) in counts.iter().enumerate().filter(|(_, c)| **c > 0) {
        let n = x.len() as u32;
        let h = c as f64 / maxc as f64;
        x.extend([edges[i], edges[i + 1], edges[i + 1], edges[i]]);
        y.extend([0.0, 0.0, h, h]);
        indices.extend([[n, n + 1, n + 2], [n, n + 2, n + 3]]);
    }
    let colors = vec![HISTOGRAM_COLOR; x.len()];
    Some(Triangles::new(x, y, indices, colors))
}

/// The colormap strip under the bars, spanning only `[vmin, vmax]` (silx
/// `_updateLutItem`: the 256-entry LUT at `posMin`, `-0.09` high `0.08`). `None`
/// when the range is empty or a log axis cannot show it.
fn histogram_strip_triangles(
    lut: &[[u8; 4]],
    norm: Normalization,
    gamma: f32,
    vmin: f64,
    vmax: f64,
    height_px: f64,
) -> Option<Triangles> {
    const STEPS: usize = 256;
    if !(vmin.is_finite() && vmax.is_finite())
        || vmax <= vmin
        || (norm == Normalization::Log && vmin <= 0.0)
    {
        return None;
    }
    // Linear is silx's image over -0.09..-0.01; the other norms are `|`
    // symbols at y = -0.05, 7 px tall (symbol size 6, made odd).
    let (y0, y1) = if norm == Normalization::Linear {
        (HISTOGRAM_Y_MIN + 0.01, HISTOGRAM_Y_MIN + 0.09)
    } else {
        let half = 3.5 * HISTOGRAM_Y_SPAN / height_px;
        (-0.05 - half, -0.05 + half)
    };
    // Linear: the image's 256 equal cells. Otherwise 256 ticks on
    // `linspace`/`geomspace` (`i / 255`), each drawn up to the midpoints to
    // its neighbours.
    let tick = |i: usize| histogram_axis_value(i as f64 / (STEPS - 1) as f64, vmin, vmax, norm);
    let edge = |i: usize| match norm {
        Normalization::Linear => vmin + (vmax - vmin) * i as f64 / STEPS as f64,
        _ if i == 0 => vmin,
        _ if i == STEPS => vmax,
        _ => 0.5 * (tick(i - 1) + tick(i)),
    };
    let (mut x, mut y, mut colors, mut indices) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for s in 0..STEPS {
        let (a, b) = (edge(s), edge(s + 1));
        let c = histogram_strip_color(lut, norm, gamma, s as f64);
        let n = x.len() as u32;
        x.extend([a, b, b, a]);
        y.extend([y0, y0, y1, y1]);
        colors.extend([egui::Color32::from_rgb(c[0], c[1], c[2]); 4]);
        indices.extend([[n, n + 1, n + 2], [n, n + 2, n + 3]]);
    }
    Some(Triangles::new(x, y, indices, colors))
}

/// Inverse of the axis mapping over `[lo, hi]`: linear, or logarithmic under Log.
fn histogram_axis_value(t: f64, lo: f64, hi: f64, norm: Normalization) -> f64 {
    if norm == Normalization::Log && lo > 0.0 && hi > 0.0 {
        (lo.ln() + t * (hi.ln() - lo.ln())).exp()
    } else {
        lo + t * (hi - lo)
    }
}

/// Colour of the strip under the histogram for ramp entry `value` (`0..=255`) across the colormap
/// range — silx `_updateLutItem`: a 0..255 LUT on the axis, keeping the
/// dialog's normalization except Linear and Log, whose axis already carries it.
fn histogram_strip_color(lut: &[[u8; 4]], norm: Normalization, gamma: f32, value: f64) -> [u8; 4] {
    let norm = match norm {
        Normalization::Linear | Normalization::Log => Normalization::Linear,
        other => other,
    };
    let mut cmap = Colormap::new(ColormapName::Gray, 0.0, 255.0)
        .with_normalization(norm)
        .with_gamma(gamma);
    cmap.lut = lut.to_vec();
    cmap.color_at(value)
}

/// The auto-histogram data range for a normalization — silx
/// `_computeNormalizedDataRange` (ColormapDialog.py:445-476): `Linear`/`Gamma`
/// use the finite `(min, max)`; `Log` and `Sqrt` clip the lower bound to the
/// smallest strictly-positive finite value (silx
/// `min_max(data, min_positive=True)` → `(minimum, min_positive, maximum)`,
/// :1208-1214, indexed `[1], [2]` for both LOG and SQRT). Returns `None` when
/// there is no finite value, or no positive one under `Log`/`Sqrt` (silx
/// `_computeNormalizedHistogram` bails when the range has a `None` bound).
///
/// `range` is `[minimum, min_positive, maximum]`: [`compute_data_range`] of the
/// data, or the one set with [`ColormapDialog::set_data_range`] (silx
/// `_getDataRange`).
fn range_for_norm(range: [f64; 3], norm: Normalization) -> Option<(f64, f64)> {
    let [min, min_positive, max] = range;
    match norm {
        Normalization::Log | Normalization::Sqrt => {
            if !min_positive.is_finite() {
                return None;
            }
            Some((min_positive, max))
        }
        // silx: `norm in (LINEAR, GAMMA, ARCSINH)` → (min, max) (:455-456).
        Normalization::Linear | Normalization::Gamma | Normalization::Arcsinh => Some((min, max)),
    }
}

/// Whether `data` holds no finite value, so silx's `computeDataRange` warns
/// "Image data does not contain any real value" and substitutes its fallback.
fn has_no_real_value(data: &[f64]) -> bool {
    !data.iter().any(|v| v.is_finite())
}

/// `[minimum, min_positive, maximum]` of the finite values — silx
/// `ColormapDialog.computeDataRange` (:1199-1222), which falls back to
/// `(1.0, 1.0, 10.0)` when no value is finite. `min_positive` is infinite when
/// no finite value is positive.
fn compute_data_range(data: &[f64]) -> [f64; 3] {
    if has_no_real_value(data) {
        return [1.0, 1.0, 10.0];
    }
    let mut min = f64::INFINITY;
    let mut min_positive = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for &v in data.iter().filter(|v| v.is_finite()) {
        min = min.min(v);
        max = max.max(v);
        if v > 0.0 {
            min_positive = min_positive.min(v);
        }
    }
    [min, min_positive, max]
}

/// The first displayable bin of a histogram under `norm` — silx
/// `_computeNormalizedHistogram`'s lower-edge validity clip
/// (ColormapDialog.py:409-418): a bin is kept when its LOWER edge satisfies
/// the normalizer's `is_valid` (`Log`: `> 0`, `Sqrt`: `>= 0`,
/// math/colormap.py:416-435; `Linear`/`Gamma`: always). Edges increase
/// monotonically, so everything from the first valid bin on is displayable;
/// `None` when every lower edge is invalid (silx returns `(None, None)`).
fn first_valid_bin(edges: &[f64], n_bins: usize, norm: Normalization) -> Option<usize> {
    let valid = |e: f64| match norm {
        Normalization::Log => e > 0.0,
        Normalization::Sqrt => e >= 0.0,
        // Arcsinh has the default all-valid `is_valid` in silx.
        Normalization::Linear | Normalization::Gamma | Normalization::Arcsinh => true,
    };
    edges.get(..n_bins)?.iter().position(|&e| valid(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Item 1: NaN color control ───────────────────────────────────────────

    /// silx `ColormapDialog` opens at its layout size, 352 x 499 (measured on
    /// the `QDialog` capture), for a standalone dialog and one built per plot.
    #[test]
    fn dialog_opens_at_silx_size() {
        let want = egui::vec2(352.0, 499.0);
        assert_eq!(ColormapDialog::new().win.size(), want);
        assert_eq!(ColormapDialog::for_plot(1).win.size(), want);
    }

    #[test]
    fn nan_color_defaults_to_silx_transparent_white() {
        // silx Colormap._DEFAULT_NAN_COLOR = (255, 255, 255, 0).
        let dialog = ColormapDialog::new();
        assert_eq!(dialog.nan_color, [255, 255, 255, 0]);
    }

    #[test]
    fn enter_moves_from_the_min_field_to_max_and_on_to_close() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().set_range_pinned(1.0, 3.0);
        let mut h = dialog_harness(&dialog, &[1.0, 4.0]);
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .click();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        let max = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .nth(1)
            .unwrap();
        assert!(max.accesskit_node().is_focused(), "Max after Min");
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.get_by_label("Close").accesskit_node().is_focused());
        assert!(dialog.borrow().open, "Enter did not press Close yet");
    }

    #[test]
    fn a_dialog_with_no_data_draws_the_default_range_markers() {
        for (norm, range) in [
            (Normalization::Linear, [0.0, 1.0]),
            (Normalization::Log, [1.0, 10.0]),
        ] {
            let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
            dialog.borrow_mut().open = true;
            dialog.borrow_mut().normalization = norm;
            let d = dialog.clone();
            let mut cmap = Colormap::autoscale(ColormapName::Gray);
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(500.0, 700.0))
                .build_ui(move |ui| {
                    d.borrow_mut()
                        .show_colormap(ui.ctx(), &mut cmap, &ColormapSource::default());
                });
            h.run();
            let d = dialog.borrow();
            assert!(d.histogram_area.is_some(), "{norm:?}");
            let markers: Vec<f64> = d
                .histogram_plot
                .markers
                .iter()
                .map(|m| m.position().0)
                .collect();
            assert_eq!(markers, range, "{norm:?}");
        }
    }

    #[test]
    fn raising_the_alpha_of_the_default_nan_color_keeps_it_white() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 4.0]);
        h.get_by_role(egui::accesskit::Role::ColorWell).click();
        h.run();
        h.get_by_value("A 0").click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("128".to_owned()));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(dialog.borrow().nan_color, [255, 255, 255, 128]);
    }

    #[test]
    fn with_colormap_carries_over_nan_color() {
        let source = Colormap::viridis(0.0, 1.0).with_nan_color([1, 2, 3, 4]);
        let dialog = ColormapDialog::new().with_colormap(&source);
        assert_eq!(dialog.nan_color, [1, 2, 3, 4]);
        assert_eq!(dialog.build_colormap(0.0, 1.0).nan_color, [1, 2, 3, 4]);
    }

    // ── Item 2: percentile bounds fields ────────────────────────────────────

    #[test]
    fn percentiles_default_to_silx_defaults() {
        let dialog = ColormapDialog::new();
        assert_eq!(
            dialog.colormap.autoscale_percentiles,
            crate::core::colormap::DEFAULT_PERCENTILES
        );
    }

    #[test]
    fn dialog_mode_lives_in_the_colormap_it_builds_and_restores() {
        let mut source = Colormap::autoscale(ColormapName::Gray);
        source.autoscale_mode = AutoscaleMode::Stddev3;
        let mut dialog = ColormapDialog::new().with_colormap(&source);
        assert_eq!(dialog.colormap.autoscale_mode, AutoscaleMode::Stddev3);
        dialog.colormap.autoscale_mode = AutoscaleMode::Percentile;
        dialog.colormap.autoscale_percentiles = (5.0, 95.0);
        let built = dialog.build_colormap(0.0, 1.0);
        assert_eq!(built.autoscale_mode, AutoscaleMode::Percentile);
        assert_eq!(built.autoscale_percentiles, (5.0, 95.0));
    }

    #[test]
    fn percentile_fields_round_trip_edited_values() {
        // The (low, high) DragValues are bound directly to `self.percentiles`;
        // editing them stores and returns the values verbatim.
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = true;
        dialog.colormap.autoscale_mode = AutoscaleMode::Percentile;
        dialog.colormap.autoscale_percentiles = (2.5, 97.5);
        assert_eq!(dialog.colormap.autoscale_percentiles, (2.5, 97.5));
        // The chosen percentiles round-trip into the colormap's autoscale
        // percentiles via the public AutoscaleMode::range consumer (the dialog
        // stores them; the range computation in 6B-2 reads them back).
        let (lo, hi) = dialog.colormap.autoscale_percentiles;
        let (rmin, rmax) = AutoscaleMode::Percentile.range(
            Normalization::Linear,
            &(0..=100).map(|i| i as f64).collect::<Vec<_>>(),
            (lo, hi),
        );
        // percentile 2.5 -> 2.5, 97.5 -> 97.5 over 0..=100 (numpy linear interp).
        assert!((rmin - 2.5).abs() < 1e-9, "rmin {rmin}");
        assert!((rmax - 97.5).abs() < 1e-9, "rmax {rmax}");
    }

    // ── Row 133: autoscale from raw pixels honors the selected mode ──────────

    #[test]
    fn autoscale_range_uses_selected_mode_not_always_minmax() {
        // Row 133 regression: the dialog must compute the autoscale range for
        // its CURRENT mode + percentiles over the raw pixels, not always fall
        // back to MinMax (which is what the aggregated-stats path produced).
        let data: Vec<f64> = (0..100).map(|i| i as f64).collect(); // 0..=99
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = true;

        dialog.colormap.autoscale_mode = AutoscaleMode::MinMax;
        let minmax = dialog.autoscale_range(&data);
        assert_eq!(minmax, (0.0, 99.0));

        // Percentile (10, 90) is strictly tighter than min/max — a MinMax
        // fallback would instead equal `minmax`, so this proves the mode is
        // honored — and must match the public AutoscaleMode::range computation
        // with the dialog's percentiles.
        dialog.colormap.autoscale_mode = AutoscaleMode::Percentile;
        dialog.colormap.autoscale_percentiles = (10.0, 90.0);
        let pct = dialog.autoscale_range(&data);
        assert_eq!(
            pct,
            AutoscaleMode::Percentile.range(Normalization::Linear, &data, (10.0, 90.0))
        );
        assert!(
            pct.0 > minmax.0 && pct.1 < minmax.1,
            "percentile {pct:?} must be tighter than minmax {minmax:?}"
        );

        // Stddev3 likewise routes through the public computation for the mode.
        dialog.colormap.autoscale_mode = AutoscaleMode::Stddev3;
        assert_eq!(
            dialog.autoscale_range(&data),
            AutoscaleMode::Stddev3.range(
                Normalization::Linear,
                &data,
                dialog.colormap.autoscale_percentiles
            )
        );
    }

    #[test]
    fn autoscale_range_honors_the_dialog_normalization() {
        // R1-9: the dialog's autoscale is normalization-aware (silx
        // _computeAutoscaleRange, colors.py:682-692). Counting data with
        // zeros under a log dialog autoscales to (min positive, max), not to
        // a vmin of 0 that collapses the log mapping.
        let data = [0.0, 0.0, 0.5, 100.0];
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = true;
        dialog.colormap.autoscale_mode = AutoscaleMode::MinMax;

        dialog.normalization = Normalization::Log;
        assert_eq!(dialog.autoscale_range(&data), (0.5, 100.0));

        dialog.normalization = Normalization::Linear;
        assert_eq!(dialog.autoscale_range(&data), (0.0, 100.0));
    }

    // ── R2-14: per-bound autoscale (silx `_BoundaryWidget`) ──────────────────

    #[test]
    fn dialog_defaults_to_both_bounds_auto() {
        let dialog = ColormapDialog::new();
        assert!(dialog.vmin_auto);
        assert!(dialog.vmax_auto);
    }

    #[test]
    fn resolve_bounds_both_auto_takes_the_data_range() {
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = true;
        assert_eq!(dialog.resolve_bounds(3.0, 90.0), (3.0, 90.0));
    }

    #[test]
    fn resolve_bounds_pins_vmax_and_tracks_vmin() {
        // The silx workflow the finding names: pin vmax, let vmin autoscale.
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = false;
        dialog.vmax = 100.0;
        // Auto vmin follows the data min; pinned vmax stays.
        assert_eq!(dialog.resolve_bounds(3.0, 90.0), (3.0, 100.0));
    }

    #[test]
    fn resolve_bounds_pins_vmin_and_tracks_vmax() {
        // The inverse: pin vmin, let vmax autoscale.
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = false;
        dialog.vmin = -5.0;
        dialog.vmax_auto = true;
        assert_eq!(dialog.resolve_bounds(3.0, 90.0), (-5.0, 90.0));
    }

    #[test]
    fn resolve_bounds_both_pinned_ignores_the_data() {
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = false;
        dialog.vmax_auto = false;
        dialog.vmin = 10.0;
        dialog.vmax = 20.0;
        assert_eq!(dialog.resolve_bounds(-1000.0, 1000.0), (10.0, 20.0));
    }

    #[test]
    fn resolve_bounds_repairs_a_pinned_invalid_bound_under_log() {
        // A pinned vmin <= 0 is invalid under Log → repaired to the data-driven
        // fmin per side, while the pinned vmax is kept (silx getColormapRange).
        let mut dialog = ColormapDialog::new();
        dialog.normalization = Normalization::Log;
        dialog.vmin_auto = false;
        dialog.vmin = 0.0;
        dialog.vmax_auto = false;
        dialog.vmax = 50.0;
        assert_eq!(dialog.resolve_bounds(0.5, 999.0), (0.5, 50.0));
    }

    #[test]
    fn build_colormap_carries_the_per_bound_auto_flags() {
        // The applied colormap records which bounds autoscale so the state
        // round-trips through with_colormap and can re-track data downstream.
        let mut dialog = ColormapDialog::new();
        dialog.vmin_auto = true;
        dialog.vmax_auto = false;
        let cmap = dialog.build_colormap(3.0, 100.0);
        assert!(cmap.vmin_auto);
        assert!(!cmap.vmax_auto);
        // Round-trip: loading it back restores the flags.
        let restored = ColormapDialog::new().with_colormap(&cmap);
        assert!(restored.vmin_auto);
        assert!(!restored.vmax_auto);
    }

    /// Build a dialog with explicit per-bound pin/auto state for the
    /// `resolve_bounds` invalid/ordering-clamp cases (R2-41 repair + R3-6
    /// clamp), all now owned by `resolve_bounds`.
    fn dialog_with(
        norm: Normalization,
        vmin: f64,
        vmin_auto: bool,
        vmax: f64,
        vmax_auto: bool,
    ) -> ColormapDialog {
        let mut d = ColormapDialog::new();
        d.normalization = norm;
        d.vmin = vmin;
        d.vmin_auto = vmin_auto;
        d.vmax = vmax;
        d.vmax_auto = vmax_auto;
        d
    }

    #[test]
    fn resolve_bounds_keeps_a_valid_explicit_range_untouched() {
        // R2-41: both bounds valid under Log (both > 0) → explicit range as-is,
        // silx getColormapRange's early return (colors.py:723-724). The data
        // autoscale (fmin, fmax) is ignored.
        let d = dialog_with(Normalization::Log, 2.0, false, 50.0, false);
        assert_eq!(d.resolve_bounds(0.1, 999.0), (2.0, 50.0));
    }

    #[test]
    fn resolve_bounds_recovers_invalid_lower_bound_from_data_per_side() {
        // R2-41: vmin <= 0 is invalid under Log → that side becomes autoscale
        // (fmin), the valid vmax is kept, and vmin2 = min(fmin, vmax) preserves
        // ordering (silx colors.py:740-743).
        let d = dialog_with(Normalization::Log, 0.0, false, 50.0, false);
        assert_eq!(d.resolve_bounds(0.5, 999.0), (0.5, 50.0));

        // fmin above the kept vmax clamps down to vmax so vmin2 <= vmax2.
        let d = dialog_with(Normalization::Log, -1.0, false, 10.0, false);
        assert_eq!(d.resolve_bounds(42.0, 999.0), (10.0, 10.0));
    }

    #[test]
    fn resolve_bounds_recovers_invalid_upper_bound_with_max_clamp() {
        // R2-41: vmax invalid under Log → vmax2 = max(fmax, vmin2), silx's
        // "handle max <= 0 for log scale" clamp so the upper bound never sinks
        // below the (kept) lower bound (colors.py:745-748).
        let d = dialog_with(Normalization::Log, 5.0, false, 0.0, false);
        assert_eq!(d.resolve_bounds(0.1, 100.0), (5.0, 100.0));

        // fmax below the kept vmin clamps up to vmin.
        let d = dialog_with(Normalization::Log, 20.0, false, -3.0, false);
        assert_eq!(d.resolve_bounds(0.1, 8.0), (20.0, 20.0));
    }

    #[test]
    fn resolve_bounds_both_invalid_falls_back_to_full_autoscale() {
        // R2-41: both bounds invalid under Log → full data autoscale (fmin, fmax)
        // with the max clamp (colors.py:740-748).
        let d = dialog_with(Normalization::Log, 0.0, false, -1.0, false);
        assert_eq!(d.resolve_bounds(0.5, 100.0), (0.5, 100.0));
    }

    #[test]
    fn resolve_bounds_linear_norm_never_repairs() {
        // R2-41: Linear's is_valid is all-true, so even a zero/negative explicit
        // range is left untouched (silx LinearNormalization.is_valid == True).
        let d = dialog_with(Normalization::Linear, -5.0, false, 0.0, false);
        assert_eq!(d.resolve_bounds(1.0, 2.0), (-5.0, 0.0));
    }

    #[test]
    fn resolve_bounds_clamps_auto_bound_against_pinned_wrong_side() {
        // R3-6: an auto bound whose data value is VALID but on the wrong side of
        // a pinned opposite must still be clamped (silx colors.py:740-746). This
        // is the case the per-side invalid repair missed: fmin is valid, so the
        // old repair kept it, inverting the range.
        // Pin vmax=2 below data [3,90], vmin auto → degenerate-but-ordered (2,2),
        // not the inverted (3,2) that collapses the render.
        let d = dialog_with(Normalization::Linear, 0.0, true, 2.0, false);
        assert_eq!(d.resolve_bounds(3.0, 90.0), (2.0, 2.0));

        // The symmetric case: pin vmin=100 above data [3,90], vmax auto →
        // vmax2 = max(fmax=90, 100) = 100, so (100, 100), not inverted (100, 90).
        let d = dialog_with(Normalization::Linear, 100.0, false, 0.0, true);
        assert_eq!(d.resolve_bounds(3.0, 90.0), (100.0, 100.0));
    }

    // ── Histogram display (wave 6): data model ───────────────────────────────

    #[test]
    fn set_get_clear_histogram_round_trips() {
        let mut dialog = ColormapDialog::new();
        assert!(dialog.histogram().is_none());
        assert!(!dialog.histogram_user_set);

        dialog.set_histogram(vec![1, 2, 3], vec![0.0, 1.0, 2.0, 3.0]);
        assert!(dialog.histogram_user_set);
        let (counts, edges) = dialog.histogram().expect("histogram set");
        assert_eq!(counts, &[1, 2, 3]);
        assert_eq!(edges, &[0.0, 1.0, 2.0, 3.0]);

        dialog.clear_histogram();
        assert!(dialog.histogram().is_none());
        assert!(!dialog.histogram_user_set);
    }

    #[test]
    fn set_colormap_round_trips_through_colormap_and_resets_to_it() {
        let mut cmap =
            Colormap::new(ColormapName::Magma, 2.0, 8.0).with_normalization(Normalization::Log);
        cmap.vmax_auto = true;
        let mut dialog = ColormapDialog::new();
        dialog.set_colormap(&cmap);
        let got = dialog.colormap();
        assert_eq!(got.lut, cmap.lut);
        assert_eq!((got.vmin, got.vmax), (2.0, 8.0));
        assert_eq!(got.normalization, Normalization::Log);
        assert!(got.vmax_auto && !got.vmin_auto);

        dialog.vmin = 5.0;
        assert!(dialog.reset());
        assert_eq!(dialog.vmin, 2.0);
    }

    #[test]
    fn set_data_and_set_data_range_replace_the_computed_source() {
        let mut dialog = ColormapDialog::new();
        dialog.set_histogram(vec![1], vec![0.0, 1.0]);
        dialog.set_data(Some(vec![1.0, 4.0]));
        assert_eq!(dialog.data(), Some(&[1.0, 4.0][..]));
        assert!(dialog.histogram().is_none(), "set_data drops the histogram");

        dialog.set_data_range(Some([-2.0, 0.5, 9.0]));
        assert_eq!(dialog.data_range(), Some([-2.0, 0.5, 9.0]));
        assert_eq!(
            range_for_norm([-2.0, 0.5, 9.0], Normalization::Linear),
            Some((-2.0, 9.0))
        );
        assert_eq!(
            range_for_norm([-2.0, 0.5, 9.0], Normalization::Log),
            Some((0.5, 9.0))
        );

        dialog.set_data(None);
        assert!(dialog.data().is_none() && dialog.data_range().is_none());
    }

    #[test]
    fn display_mode_selects_one_range_bar_or_the_histogram() {
        let mut dialog = ColormapDialog::new();
        dialog.set_histogram(vec![3, 5], vec![1.0, 2.0, 4.0]);
        assert_eq!(dialog.display_mode(), DisplayMode::Range);
        assert_eq!(dialog.displayed_bins(), Some((vec![1], vec![1.0, 4.0])));

        dialog.set_display_mode(DisplayMode::Histogram);
        assert_eq!(
            dialog.displayed_bins(),
            Some((vec![3, 5], vec![1.0, 2.0, 4.0]))
        );

        dialog.set_display_mode(DisplayMode::Range);
        dialog.set_data_range(Some([0.0, 0.5, 9.0]));
        dialog.set_histogram(vec![3, 5], vec![1.0, 2.0, 4.0]);
        assert_eq!(dialog.displayed_bins(), Some((vec![1], vec![0.0, 9.0])));
        assert_eq!(
            DisplayMode::from_name("histogram"),
            Some(DisplayMode::Histogram)
        );
    }

    /// Measured on a PySide6 Fusion `QDoubleSpinBox(0.01..100, 4 decimals,
    /// AdaptiveDecimalStepType)`.
    #[test]
    fn gamma_steps_adaptively_like_qt() {
        for (v, up, down) in [
            (0.05, 0.051, 0.049),
            (0.1, 0.11, 0.099),
            (1.0, 1.1, 0.99),
            (2.0, 2.1, 1.9),
            (9.9, 10.0, 9.8),
            (10.0, 11.0, 9.9),
            (50.0, 51.0, 49.0),
            (99.0, 100.0, 98.0),
        ] {
            assert_eq!(gamma_step(v, true), up, "{v} up");
            assert_eq!(gamma_step(v, false), down, "{v} down");
        }
    }

    #[test]
    fn gamma_marker_maps_to_and_from_gamma_like_silx() {
        // gammaPos = vmin + range * 0.5 ** (1 / gamma)
        assert_eq!(gamma_marker_position(0.0, 10.0, 1.0), 5.0);
        assert!((gamma_marker_position(0.0, 10.0, 2.0) - 10.0 * 0.5_f64.sqrt()).abs() < 1e-12);
        assert_eq!(gamma_marker_position(3.0, 3.0, 2.0), 3.0);
        // The inverse, log(0.5) / log((pos - vmin) / (vmax - vmin)).
        for g in [0.5_f32, 1.0, 2.0, 7.5] {
            let pos = gamma_marker_position(2.0, 12.0, g);
            assert!((gamma_from_marker(pos, 2.0, 12.0) - g).abs() < 1e-4, "{g}");
        }
        // Clipped to the spin box range, with silx's edge rules.
        assert_eq!(gamma_from_marker(12.0, 2.0, 12.0), 100.0);
        assert_eq!(gamma_from_marker(2.0, 2.0, 12.0), 0.01);
        assert_eq!(gamma_from_marker(5.0, 9.0, 3.0), 1.0);
        assert_eq!(gamma_from_marker(2.0 + 1e-300, 2.0, 12.0), 0.01);

        let mut d = ColormapDialog::new();
        d.vmin = 0.0;
        d.vmax = 10.0;
        d.drag_bound(Bound::Gamma, 5.0);
        assert!((d.gamma - 1.0).abs() < 1e-6);
        assert_eq!((d.vmin, d.vmax), (0.0, 10.0));
    }

    #[test]
    fn colormap_combo_lists_the_preferred_colormaps_and_the_current_one() {
        // silx `ColormapNameComboBox`: `preferredColormaps()` in order (with
        // "reversed gray"), plus the current name when it is not preferred.
        let preferred = crate::core::colormap::preferred_colormaps();
        assert_eq!(colormap_choices(preferred.clone(), Some("gray")), preferred);
        assert!(preferred.iter().any(|n| n == "reversed gray"));
        let with_current = colormap_choices(preferred, Some("rainbow"));
        assert_eq!(with_current.last().map(String::as_str), Some("rainbow"));
        assert_eq!(
            colormap_choice_label(Some("twilight_shifted")),
            "Twilight_Shifted"
        );
        assert_eq!(colormap_choice_label(None), "Custom");
    }

    #[test]
    fn reversed_gray_survives_the_dialog_round_trip() {
        let mut d = ColormapDialog::new();
        assert!(d.set_name("reversed gray"));
        assert_eq!(d.name().as_deref(), Some("reversed gray"));
        let cmap = d.colormap();
        assert_eq!(cmap.name().as_deref(), Some("reversed gray"));
        let again = ColormapDialog::new().with_colormap(&cmap);
        assert_eq!(again.name().as_deref(), Some("reversed gray"));
        assert!(!d.set_name("no such colormap"));
    }

    #[test]
    fn histogram_strip_covers_only_the_colormap_range() {
        // silx `_updateLutItem` places the LUT between posMin and posMax; outside
        // that span no colour is drawn.
        let lut = Colormap::new(ColormapName::Gray, 0.0, 1.0).lut;
        let strip =
            histogram_strip_triangles(&lut, Normalization::Linear, 2.0, 2.0, 6.0, 200.0).unwrap();
        let min = strip.x.iter().copied().fold(f64::INFINITY, f64::min);
        let max = strip.x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert_eq!((min, max), (2.0, 6.0));
        // A log axis cannot show a range reaching 0 or below.
        assert!(
            histogram_strip_triangles(&lut, Normalization::Log, 2.0, -1.0, 100.0, 200.0).is_none()
        );
        assert!(
            histogram_strip_triangles(&lut, Normalization::Linear, 2.0, 5.0, 5.0, 200.0).is_none()
        );
    }

    /// silx's `_ColormapHistogram` is a default-backend (matplotlib) PlotWidget.
    #[test]
    fn the_histogram_plot_is_drawn_by_the_matplotlib_look() {
        let d = ColormapDialog::new();
        assert_eq!(d.histogram_plot.look, BackendLook::Matplotlib);
        assert_eq!(Plot::new(internal_plot_id()).look, BackendLook::OpenGl);
    }

    #[test]
    fn histogram_markers_are_blue_and_labelled_on_their_own_text_row() {
        // silx `addXMarker`: text "Min", "\nGamma", "\n\nMax", colour blue.
        assert_eq!(histogram_marker_label(Bound::Min), "Min");
        assert_eq!(histogram_marker_label(Bound::Gamma), "\nGamma");
        assert_eq!(histogram_marker_label(Bound::Max), "\n\nMax");
        let dialog = range_dialog(Normalization::Gamma, true);
        let d = dialog.borrow();
        let texts: Vec<_> = d
            .histogram_plot
            .markers
            .iter()
            .map(|m| m.text.clone().unwrap())
            .collect();
        assert_eq!(texts, ["Min", "\nGamma", "\n\nMax"]);
        assert!(
            d.histogram_plot
                .markers
                .iter()
                .all(|m| m.color == egui::Color32::BLUE.into())
        );
    }

    /// A dialog that has drawn the range `[1, 8]` histogram with the bounds
    /// pinned at 2 and 6.
    fn range_dialog(
        norm: Normalization,
        editable: bool,
    ) -> std::rc::Rc<std::cell::RefCell<ColormapDialog>> {
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut cmap = Colormap::autoscale(ColormapName::Gray).with_normalization(norm);
        cmap.set_editable(editable);
        dialog.borrow_mut().set_colormap(&cmap);
        dialog.borrow_mut().set_range_pinned(2.0, 6.0);
        dialog_harness(&dialog, &[1.0, 2.0, 8.0]);
        dialog
    }

    #[test]
    fn histogram_plot_frames_the_range_with_the_silx_data_margins() {
        // silx `setDataMargins(0.125, 0.125, 0.01, 0.01)`: a fraction of the span
        // on each side, in log space on a log axis.
        let dialog = range_dialog(Normalization::Linear, true);
        let (x0, x1, y0, y1) = dialog.borrow().histogram_plot.limits;
        assert!(
            (x0 - 0.125).abs() < 1e-9 && (x1 - 8.875).abs() < 1e-9,
            "{x0} {x1}"
        );
        assert!(
            (y0 + 0.111).abs() < 1e-9 && (y1 - 1.011).abs() < 1e-9,
            "{y0} {y1}"
        );
        assert_eq!(
            dialog.borrow().histogram_plot.x_label.as_deref(),
            Some("Data Values")
        );

        let dialog = range_dialog(Normalization::Log, true);
        let d = dialog.borrow();
        let (x0, x1, ..) = d.histogram_plot.limits;
        let (lo, hi) = (1f64.log10(), 8f64.log10());
        let pad = (hi - lo) * 0.125;
        assert!((x0 - 10f64.powf(lo - pad)).abs() < 1e-9, "{x0}");
        assert!((x1 - 10f64.powf(hi + pad)).abs() < 1e-9, "{x1}");
        assert_eq!(d.histogram_plot.x_scale(), Scale::Log10);
    }

    /// Press the Min marker of a histogram drawn for `editable` and drag it
    /// from data x 2 to x 4.
    fn drag_min_marker(
        editable: bool,
        max_auto: bool,
    ) -> std::rc::Rc<std::cell::RefCell<ColormapDialog>> {
        let dialog = range_dialog(Normalization::Linear, editable);
        dialog.borrow_mut().vmax_auto = max_auto;
        let d = dialog.clone();
        let mut cmap = Colormap::autoscale(ColormapName::Gray);
        cmap.set_editable(editable);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 700.0))
            .build_ui(move |ui| {
                let source = ColormapSource {
                    pixels: Some(&[1.0, 2.0, 8.0]),
                    image_width: 3,
                    points: None,
                    stats_range: None,
                    visible_bounds: None,
                    revision: 0,
                };
                d.borrow_mut().show_colormap(ui.ctx(), &mut cmap, &source);
            });
        h.run();
        let at = |x: f64| {
            let d = dialog.borrow();
            d.histogram_plot
                .transform(d.histogram_area.expect("drawn"))
                .data_to_pixel(x, 0.5)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let (from, to) = (at(2.0), at(4.0));
        h.hover_at(from);
        h.event(button(from, true));
        h.step();
        h.hover_at(from + egui::vec2(10.0, 0.0));
        h.step();
        h.hover_at(to);
        h.step();
        h.event(button(to, false));
        h.step();
        dialog
    }

    #[test]
    fn range_markers_are_constrained_to_the_finite_range_as_silx() {
        // silx `_plotMin/Max/GammaMarkerConstraint`: Min stops at vmax, Max at
        // vmin, Gamma stays inside `[vmin, vmax]`.
        let dialog = range_dialog(Normalization::Gamma, true);
        let d = dialog.borrow();
        let moved = |bound: Bound, x: f64| {
            let i = HISTOGRAM_MARKERS
                .iter()
                .position(|(_, b)| *b == bound)
                .unwrap();
            let m = &d.histogram_plot.markers[i];
            crate::core::marker::apply_constraint(&m.constraint, (4.0, 0.0), (x, 0.3)).0
        };
        assert_eq!(moved(Bound::Min, 9.0), 6.0);
        assert_eq!(moved(Bound::Min, 1.0), 1.0);
        assert_eq!(moved(Bound::Max, 1.0), 2.0);
        assert_eq!(moved(Bound::Max, 9.0), 9.0);
        assert_eq!(moved(Bound::Gamma, 9.0), 6.0);
        assert_eq!(moved(Bound::Gamma, 1.0), 2.0);
    }

    #[test]
    fn dragging_the_min_marker_of_an_editable_colormap_moves_the_bound() {
        let dialog = drag_min_marker(true, false);
        let d = dialog.borrow();
        assert!((d.vmin - 4.0).abs() < 0.1, "dragged to {}", d.vmin);
        assert!(!d.vmin_auto && !d.vmax_auto);
        assert_eq!(d.vmax, 6.0);
    }

    /// silx `_histogramRangeMoved` (dialog/ColormapDialog.py:1842-1854) passes
    /// the other bound's `getValue()`, `None` while it autoscales.
    #[test]
    fn dragging_one_marker_leaves_the_other_bound_autoscaling() {
        let dialog = drag_min_marker(true, true);
        let d = dialog.borrow();
        assert!(!d.vmin_auto);
        assert!(d.vmax_auto);
        assert_eq!(d.vmax, 8.0);
    }

    #[test]
    fn dragging_the_min_marker_of_a_non_editable_colormap_moves_nothing() {
        let dialog = drag_min_marker(false, false);
        let d = dialog.borrow();
        assert_eq!((d.vmin, d.vmax), (2.0, 6.0));
    }

    #[test]
    fn the_gamma_marker_drags_whether_or_not_the_colormap_is_editable() {
        // silx `addXMarker("Gamma", draggable=True)`.
        for editable in [true, false] {
            let dialog = range_dialog(Normalization::Gamma, editable);
            let d = dialog.borrow();
            let draggable: Vec<_> = d
                .histogram_plot
                .markers
                .iter()
                .map(|m| m.is_draggable)
                .collect();
            assert_eq!(draggable, [editable, true, editable]);
        }
    }

    #[test]
    fn the_outline_runs_along_the_baseline_of_an_empty_bin() {
        // silx strokes the whole step curve, so an empty bin shows as a line at 0.
        let dialog = range_dialog(Normalization::Linear, true);
        let d = dialog.borrow();
        let t = d.histogram_plot.transform(d.histogram_area.expect("drawn"));
        let outline =
            histogram_outline_triangles(&[1, 0, 1], &[2.0, 4.0, 6.0, 8.0], &t, 1.0).unwrap();
        let middle = t.data_to_pixel(5.0, 0.0);
        let covered = outline.x.chunks(4).zip(outline.y.chunks(4)).any(|(x, y)| {
            let (a, b) = (t.data_to_pixel(x[0], y[0]), t.data_to_pixel(x[2], y[2]));
            egui::Rect::from_two_pos(a, b).expand(0.01).contains(middle)
        });
        assert!(covered);
    }

    #[test]
    fn histogram_view_spans_the_data_and_the_displayable_range() {
        // silx `_bound` extends the plot to `[posMin, posMax]`, so a marker
        // outside the histogram stays visible and draggable.
        let v = |vmin, vmax, norm| histogram_view_range(2.0, 8.0, vmin, vmax, norm);
        assert_eq!(v(4.0, 6.0, Normalization::Linear), (2.0, 8.0));
        assert_eq!(v(-5.0, 20.0, Normalization::Linear), (-5.0, 20.0));
        // A position <= 0 is not displayable on the log axis.
        assert_eq!(v(-5.0, 20.0, Normalization::Log), (2.0, 20.0));
        assert_eq!(v(0.5, 6.0, Normalization::Log), (0.5, 8.0));
    }

    #[test]
    fn histogram_axis_is_logarithmic_only_under_the_log_normalization() {
        // silx `_updateDisplayMode`: LOGARITHM → log X axis, every other
        // normalization → linear axis.
        assert_eq!(histogram_axis_scale(Normalization::Log), Scale::Log10);
        for norm in [
            Normalization::Linear,
            Normalization::Sqrt,
            Normalization::Gamma,
            Normalization::Arcsinh,
        ] {
            assert_eq!(histogram_axis_scale(norm), Scale::Linear);
        }
    }

    #[test]
    fn non_linear_strip_is_a_7_px_band_centred_at_minus_0_05() {
        // silx draws Log and the other norms as a scatter of `|` symbols at
        // y = -0.05: size 6 -> 7 px tall. Linear stays the image (-0.09..-0.01).
        let lut = Colormap::new(ColormapName::Viridis, 0.0, 1.0).lut;
        let extent = |norm, px| {
            let t = histogram_strip_triangles(&lut, norm, 2.0, 1.0, 100.0, px).unwrap();
            let lo = t.y.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = t.y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (lo, hi)
        };
        let (lo, hi) = extent(Normalization::Linear, 200.0);
        assert!((lo + 0.09).abs() < 1e-12 && (hi + 0.01).abs() < 1e-12);
        let half = 3.5 * HISTOGRAM_Y_SPAN / 200.0;
        for norm in [Normalization::Log, Normalization::Sqrt] {
            let (lo, hi) = extent(norm, 200.0);
            assert!(
                (lo + 0.05 + half).abs() < 1e-12 && (hi + 0.05 - half).abs() < 1e-12,
                "{norm:?} {lo} {hi}"
            );
        }
    }

    #[test]
    fn histogram_strip_cell_i_is_the_colormap_of_value_i_as_silx() {
        // silx `_updateLutItem` colours entry `i` of a 0..255 ramp through the
        // 0..255 colormap (the normalization too, except Linear/Log): the cell
        // for tick `i` has exactly `color_at(i)`; ticks sit on `linspace`
        // (`geomspace` under Log) and the strip spans `[vmin, vmax]`.
        let lut = Colormap::new(ColormapName::Viridis, 0.0, 1.0).lut;
        for norm in [
            Normalization::Linear,
            Normalization::Log,
            Normalization::Sqrt,
        ] {
            let strip = histogram_strip_triangles(&lut, norm, 2.0, 1.0, 100.0, 200.0).unwrap();
            let cmap_norm = if norm == Normalization::Log {
                Normalization::Linear
            } else {
                norm
            };
            let mut cmap =
                Colormap::new(ColormapName::Viridis, 0.0, 255.0).with_normalization(cmap_norm);
            cmap.lut = lut.clone();
            for i in 0..256 {
                let c = strip.colors[4 * i];
                assert_eq!(
                    [c.r(), c.g(), c.b()],
                    cmap.color_at(i as f64)[..3],
                    "{norm:?} cell {i}"
                );
            }
            if norm == Normalization::Log {
                // tick 128 of geomspace(1, 100, 256) lies inside its cell
                let tick = 100f64.powf(128.0 / 255.0);
                assert!(
                    strip.x[4 * 128] <= tick && tick <= strip.x[4 * 128 + 1],
                    "{tick}"
                );
            }
        }
    }

    #[test]
    fn histogram_strip_applies_the_normalization_over_the_lut() {
        // silx `_updateLutItem`: the strip is a 0..255 colormap that keeps the
        // dialog's normalization, except LINEAR and LOGARITHM which use a
        // linear LUT on a linear/log axis.
        let name = ColormapName::Viridis;
        let lut = Colormap::new(name, 0.0, 1.0).lut;
        let linear = Colormap::new(name, 0.0, 255.0);
        let sqrt = Colormap::new(name, 0.0, 255.0).with_normalization(Normalization::Sqrt);
        let at = |norm, t| histogram_strip_color(&lut, norm, 2.0, t);
        assert_eq!(at(Normalization::Linear, 63.75), linear.color_at(63.75));
        assert_eq!(at(Normalization::Log, 63.75), linear.color_at(63.75));
        assert_eq!(at(Normalization::Sqrt, 63.75), sqrt.color_at(63.75));
        assert_ne!(
            at(Normalization::Sqrt, 63.75),
            at(Normalization::Linear, 63.75)
        );
    }

    // ── R2-24: normalization-dependent histogram range & validity ────────────

    #[test]
    fn normalized_range_clips_to_min_positive_for_log_and_sqrt() {
        // silx _computeNormalizedDataRange: LOG and SQRT both take
        // (min_positive, max) (ColormapDialog.py:455-459); LINEAR/GAMMA take
        // the full finite (min, max).
        let data = [-4.0, -1.0, 0.0, 0.5, 2.0, 8.0, f64::NAN];
        assert_eq!(
            range_for_norm(compute_data_range(&data), Normalization::Sqrt),
            Some((0.5, 8.0))
        );
        assert_eq!(
            range_for_norm(compute_data_range(&data), Normalization::Log),
            Some((0.5, 8.0))
        );
        assert_eq!(
            range_for_norm(compute_data_range(&data), Normalization::Linear),
            Some((-4.0, 8.0))
        );
        assert_eq!(
            range_for_norm(compute_data_range(&data), Normalization::Gamma),
            Some((-4.0, 8.0))
        );
        // No positive value: LOG/SQRT have no range; LINEAR still does.
        let negatives = [-3.0, -1.0, 0.0];
        assert_eq!(
            range_for_norm(compute_data_range(&negatives), Normalization::Sqrt),
            None
        );
        assert_eq!(
            range_for_norm(compute_data_range(&negatives), Normalization::Log),
            None
        );
        assert_eq!(
            range_for_norm(compute_data_range(&negatives), Normalization::Linear),
            Some((-3.0, 0.0))
        );
        // No finite value at all: silx computeDataRange falls back to
        // (1, 1, 10) for every normalization (ColormapDialog.py:1216-1220).
        for norm in [
            Normalization::Linear,
            Normalization::Log,
            Normalization::Sqrt,
            Normalization::Gamma,
        ] {
            assert_eq!(
                range_for_norm(compute_data_range(&[f64::NAN, f64::INFINITY]), norm),
                Some((1.0, 10.0))
            );
        }
        assert!(has_no_real_value(&[f64::NAN]));
        assert!(!has_no_real_value(&[f64::NAN, 2.0]));
    }

    #[test]
    fn first_valid_bin_applies_the_normalizer_validity_to_lower_edges() {
        // silx _computeNormalizedHistogram clips a user histogram to the bins
        // whose LOWER edge is valid (ColormapDialog.py:409-418); Log needs
        // > 0, Sqrt >= 0 (is_valid, math/colormap.py:416-435).
        let edges = [-1.0, 0.0, 1.0, 2.0];
        assert_eq!(first_valid_bin(&edges, 3, Normalization::Log), Some(2));
        assert_eq!(first_valid_bin(&edges, 3, Normalization::Sqrt), Some(1));
        assert_eq!(first_valid_bin(&edges, 3, Normalization::Linear), Some(0));
        assert_eq!(first_valid_bin(&edges, 3, Normalization::Gamma), Some(0));
        // Every lower edge invalid -> nothing displayable (silx (None, None)).
        assert_eq!(
            first_valid_bin(&[-3.0, -2.0, -1.0], 2, Normalization::Log),
            None
        );
    }

    // ── OK/Cancel, Reset, scale-to buttons, draggable range ─────────────────

    #[test]
    fn reset_and_cancel_revert_to_the_state_stored_on_open() {
        let mut dialog = ColormapDialog::new();
        dialog.store_state();
        assert!(dialog.set_name("magma"));
        dialog.vmin_auto = false;
        dialog.vmin = 5.0;
        assert!(dialog.reset());
        assert_eq!(dialog.name().as_deref(), Some("gray"));
        assert!(dialog.vmin_auto);
        assert!(!dialog.reset(), "nothing left to revert");

        assert!(dialog.set_name("magma"));
        dialog.open = true;
        assert!(dialog.reject());
        assert_eq!(dialog.name().as_deref(), Some("gray"));
        assert!(!dialog.open);
    }

    #[test]
    fn accept_makes_the_current_state_the_new_reset_point() {
        let mut dialog = ColormapDialog::new();
        dialog.store_state();
        assert!(dialog.set_name("magma"));
        dialog.open = true;
        dialog.accept();
        assert!(!dialog.open);
        assert!(dialog.set_name("gray"));
        dialog.reset();
        assert_eq!(dialog.name().as_deref(), Some("magma"));
    }

    #[test]
    fn pixels_in_bounds_scans_the_pixels_under_the_data_rectangle() {
        // silx setColormapRangeFromDataBounds: 4x4 image at origin (10, 20),
        // scale (2, 2); rows ystart=int((ymin-oy)/sy), ystop=ceil(...).
        let pixels: Vec<f64> = (0..16).map(f64::from).collect();
        let geometry = ImageGeometry {
            origin: (10.0, 20.0),
            scale: (2.0, 2.0),
            alpha: 1.0,
        };
        // x 12..16 -> cols 1..3, y 22..26 -> rows 1..3: pixels 5,6,9,10.
        let r = pixels_in_bounds(&pixels, 4, &geometry, (12.0, 16.0, 22.0, 26.0));
        assert_eq!(r, vec![5.0, 6.0, 9.0, 10.0]);
        // A rectangle outside the image selects nothing.
        assert!(pixels_in_bounds(&pixels, 4, &geometry, (-50.0, -40.0, -50.0, -40.0)).is_empty());
    }

    #[test]
    fn scale_to_bounds_pins_both_bounds() {
        let mut dialog = ColormapDialog::new();
        dialog.set_range_pinned(2.0, 7.0);
        assert!(!dialog.vmin_auto && !dialog.vmax_auto);
        assert_eq!((dialog.vmin, dialog.vmax), (2.0, 7.0));
    }

    #[test]
    fn dragging_a_histogram_marker_moves_only_that_bound() {
        let mut dialog = ColormapDialog::new();
        dialog.vmin = 2.0;
        dialog.vmax = 8.0;
        dialog.drag_bound(Bound::Min, 4.0);
        assert_eq!((dialog.vmin, dialog.vmax), (4.0, 8.0));
        assert!(!dialog.vmin_auto && dialog.vmax_auto);
    }

    /// silx `ColormapDialog` is not tied to a plot: `setColormap` plus
    /// `setData` are enough. With no plot, "Visible Area" rescales the edited
    /// colormap to the pixels under the given view.
    #[test]
    fn dialog_edits_a_colormap_with_no_plot() {
        use egui_kittest::kittest::Queryable;
        let cmap = std::rc::Rc::new(std::cell::RefCell::new(Colormap::autoscale(
            ColormapName::Gray,
        )));
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(
            ColormapDialog::new().with_colormap(&cmap.borrow()),
        ));
        dialog.borrow_mut().open = true;
        let pixels = [1.0, 2.0, 3.0, 4.0];
        let (c, d) = (cmap.clone(), dialog.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 700.0))
            .build_ui(move |ui| {
                let source = ColormapSource {
                    pixels: Some(&pixels),
                    image_width: 4,
                    points: None,
                    stats_range: None,
                    visible_bounds: Some((0.0, 2.0, 0.0, 1.0)),
                    revision: 0,
                };
                d.borrow_mut()
                    .show_colormap(ui.ctx(), &mut c.borrow_mut(), &source);
            });
        h.run();
        h.get_by_label("Visible Area").click();
        h.run();
        let edited = cmap.borrow();
        assert_eq!((edited.vmin, edited.vmax), (1.0, 2.0));
        assert!(!edited.vmin_auto && !edited.vmax_auto);
    }

    /// An open dialog over `pixels`, driven headless.
    fn dialog_harness(
        dialog: &std::rc::Rc<std::cell::RefCell<ColormapDialog>>,
        pixels: &'static [f64],
    ) -> egui_kittest::Harness<'static> {
        dialog_harness_in(
            egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(500.0, 700.0)),
            dialog,
            pixels,
        )
    }

    fn dialog_harness_in(
        builder: egui_kittest::HarnessBuilder<()>,
        dialog: &std::rc::Rc<std::cell::RefCell<ColormapDialog>>,
        pixels: &'static [f64],
    ) -> egui_kittest::Harness<'static> {
        let d = dialog.clone();
        d.borrow_mut().open = true;
        let mut cmap = Colormap::autoscale(ColormapName::Gray);
        let mut h = builder.build_ui(move |ui| {
            let source = ColormapSource {
                pixels: Some(pixels),
                image_width: pixels.len(),
                points: None,
                stats_range: None,
                visible_bounds: None,
                revision: 0,
            };
            d.borrow_mut().show_colormap(ui.ctx(), &mut cmap, &source);
        });
        h.run();
        h
    }

    /// silx `_updateWidgetRange` shows the resolved range in an autoscaling
    /// bound, so un-checking Auto (`_minAutoscaleUpdated`) pins that value.
    /// silx `_BoundaryWidget`: a "Min"/"Max" label and an icon toggle
    /// ("Toggle auto scale"); the "auto" checkbox is hidden there.
    #[test]
    fn bounds_have_min_max_labels_and_icon_toggles_not_an_auto_checkbox() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(h.query_all_by_label("Toggle auto scale").count(), 2);
        assert_eq!(h.query_all_by_label("Min").count(), 1);
        assert_eq!(h.query_all_by_label("Max").count(), 1);
        assert_eq!(h.query_all_by_label("Auto").count(), 0);
    }

    /// silx `_BoundaryWidget` puts the auto toggle inside the `FloatEdit` as a
    /// leading action: the frame spans icon and text and is 140 px wide.
    #[test]
    fn the_auto_toggle_sits_inside_the_bound_fields_frame() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let fields: Vec<egui::Rect> = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .take(2)
            .map(|n| n.rect())
            .collect();
        let toggles: Vec<egui::Rect> = h
            .get_all_by_label("Toggle auto scale")
            .map(|n| n.rect())
            .collect();
        assert_eq!(fields.len(), 2);
        for (field, toggle) in fields.iter().zip(&toggles) {
            assert_eq!(field.width(), 140.0);
            assert!(field.contains_rect(*toggle), "{field:?} vs {toggle:?}");
            // `QLineEditIconButton`: icon 16 + 6 by 16 + 2, `PM_LineEditIconMargin`
            // (icon / 4) in from the left, centred by `positionSideWidgets`
            // (qlineedit_p.cpp:521-548, 492-495).
            assert_eq!(toggle.size(), egui::vec2(22.0, 18.0));
            assert_eq!(toggle.min.x - field.min.x, 4.0);
            assert_eq!(
                toggle.min.y - field.min.y,
                ((field.height() - 18.0) / 2.0).floor()
            );
        }
    }

    /// A text too long for the field, scrolled to its start, begins where silx's
    /// does: `QLineEdit` offscreen puts it 29 px into the 140 px frame.
    #[test]
    fn a_bound_fields_text_starts_after_the_leading_action_as_in_qt() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().vmin_auto = false;
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let field = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap();
        let left = field.rect().left();
        field.focus();
        h.run();
        let long = "1234567890123456789012345";
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(long.to_owned()));
        h.run();
        h.key_press(egui::Key::Home);
        h.run();
        let x = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == long => {
                    Some(t.pos.x + t.galley.rows[0].pos.x)
                }
                _ => None,
            })
            .expect("the typed text");
        // The text is on whole pixels; the frame's are where its fractional
        // left edge rounds.
        assert_eq!(x - left.round(), 29.0);
    }

    #[test]
    fn unchecking_auto_pins_the_displayed_bound() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        {
            let d = dialog.borrow();
            assert!(d.vmin_auto && d.vmax_auto);
            assert_eq!((d.vmin, d.vmax), (1.0, 4.0), "auto bounds show the data");
        }
        h.get_all_by_label("Toggle auto scale")
            .next()
            .unwrap()
            .click();
        h.run();
        let d = dialog.borrow();
        assert!(!d.vmin_auto && d.vmax_auto);
        assert_eq!(d.vmin, 1.0, "the pinned min is the value that was shown");
    }

    /// silx `_minValueUpdated` / `_maxValueUpdated`: an edited bound cannot
    /// cross a pinned opposite bound, and is pinned itself.
    #[test]
    fn an_edited_bound_stops_at_the_pinned_opposite_bound() {
        let mut d = ColormapDialog::new();
        d.set_range_pinned(2.0, 5.0);
        d.edit_bound(Bound::Min, 9.0);
        assert_eq!((d.vmin, d.vmax), (5.0, 5.0));
        d.set_range_pinned(2.0, 5.0);
        d.edit_bound(Bound::Max, -1.0);
        assert_eq!((d.vmin, d.vmax), (2.0, 2.0));
        d.vmax_auto = true;
        d.vmax = 5.0;
        d.edit_bound(Bound::Min, 9.0);
        assert_eq!(d.vmin, 9.0, "an autoscaling opposite bound does not limit");
        assert!(!d.vmin_auto);
    }

    /// silx `_applyColormap`: every editing control follows
    /// `colormap.isEditable()`, and `_updateResetButton` keeps Reset off.
    #[test]
    fn a_non_editable_colormap_disables_the_editing_controls() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut cmap = Colormap::autoscale(ColormapName::Gray);
        cmap.set_editable(false);
        dialog.borrow_mut().set_colormap(&cmap);
        dialog.borrow_mut().set_range_pinned(1.0, 3.0);
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        for combo in h.get_all_by_role(egui::accesskit::Role::ComboBox) {
            assert!(combo.accesskit_node().is_disabled());
        }
        for toggle in h.get_all_by_label("Toggle auto scale") {
            assert!(toggle.accesskit_node().is_disabled());
        }
        assert!(h.get_by_label("Autoscale").accesskit_node().is_disabled());
        assert!(h.get_by_label("Reset").accesskit_node().is_disabled());
        assert!(!dialog.borrow().colormap().editable);
    }

    /// silx `ColormapDialog` form: the histogram sits above the Min/Max
    /// range row, whose "Min" and "Max" captions share one line.
    #[test]
    fn histogram_precedes_a_min_max_row_with_shared_captions() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let y = |label: &str| h.get_by_label(label).rect().top();
        let histogram = h
            .get_by_label_contains("Display the data histogram")
            .rect()
            .top();
        assert!(histogram < y("Min"), "histogram above the bounds");
        assert_eq!(y("Min"), y("Max"));
        assert!(y("Max") < y("Scale:"));
    }

    /// The last row of dark ink inside `rect` of a rendered `width`-wide RGBA image.
    fn ink_bottom(width: u32, rgba: &[u8], rect: egui::Rect) -> Option<u32> {
        (rect.top() as u32..rect.bottom() as u32).rev().find(|&y| {
            (rect.left() as u32..rect.right() as u32).any(|x| {
                let i = ((y * width + x) * 4) as usize;
                u32::from(rgba[i]) + u32::from(rgba[i + 1]) + u32::from(rgba[i + 2]) < 3 * 120
            })
        })
    }

    /// silx sets `scaleLabel.setAlignment(Qt.AlignTop)` (ColormapDialog.py:1092):
    /// in the 9 pt Fusion dump, "Scale:" has its last ink row 12 px below the top
    /// of its row (glyph rows 364..372 of a row starting at 360, an ascent of 13).
    #[test]
    fn scale_caption_is_top_aligned_with_the_autoscale_row() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let mut h = dialog_harness_in(
            egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(500.0, 700.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs)),
            &dialog,
            &[1.0, 2.0, 3.0, 4.0],
        );
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let cell = h.get_by_label("Scale:").rect();
        let bottom = ink_bottom(w, &raw, cell).unwrap();
        // `QLabel` AlignTop sets the baseline `ascent` below the row's top, so the
        // last ink row is the one above it (the dump's 13 px ascent gives 12).
        let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
        let (ascent, _) = crate::widget::qt_font_metrics::font_metrics(&h.ctx, &font);
        assert_eq!(bottom, cell.top() as u32 + ascent as u32 - 1);
    }

    /// The percentile slider and the combo above it, in the 9 pt Fusion dump.
    fn percentile_slider_and_combo(h: &egui_kittest::Harness<'_>) -> (egui::Rect, egui::Rect) {
        use egui_kittest::kittest::Queryable;
        let combo = h
            .get_all_by_role(egui::accesskit::Role::ComboBox)
            .last()
            .unwrap()
            .rect();
        (h.get_by_role(egui::accesskit::Role::Slider).rect(), combo)
    }

    /// silx's percentile `QSlider` is 20 px high, with its ticks, 12 px under the
    /// top of the widget that sits 6 px below the Scale row.
    #[test]
    fn percentile_slider_is_20_px_high_12_px_under_the_widget_top() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let (slider, combo) = percentile_slider_and_combo(&h);
        // The row is as tall as the taller of the button and the combo.
        let row_bottom = h
            .get_by_label("Autoscale")
            .rect()
            .bottom()
            .max(combo.bottom());
        assert_eq!(
            (slider.top(), slider.height()),
            (row_bottom + 6.0 + 12.0, 20.0)
        );
        assert_eq!(slider.left(), combo.left() + 9.0);
    }

    /// silx `_AutoScaleButton` and `_AutoscaleModeComboBox` tooltips.
    #[test]
    fn autoscale_controls_carry_the_silx_tooltips() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        h.get_by_label("Autoscale").hover();
        h.run();
        assert!(
            h.query_by_label("Enable/disable the autoscale for both min and max")
                .is_some()
        );
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .last()
            .unwrap()
            .hover();
        h.run();
        assert!(h.query_by_label("Use the data min/max").is_some());
    }

    /// silx `_BoundaryWidget` shows each bound in a `FloatEdit` text field:
    /// read-only while the bound autoscales, committed on Enter otherwise.
    #[test]
    fn bound_fields_are_text_fields_read_only_while_auto() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let type_into_min = |h: &mut egui_kittest::Harness<'static>, text: &str| {
            let min = h
                .get_all_by_role(egui::accesskit::Role::TextInput)
                .next()
                .unwrap();
            min.click();
            h.run();
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.run();
            h.get_all_by_role(egui::accesskit::Role::TextInput)
                .next()
                .unwrap()
                .type_text(text);
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
        };
        type_into_min(&mut h, "-3");
        assert!(dialog.borrow().vmin_auto, "read-only while auto");
        assert_eq!(dialog.borrow().vmin, 1.0);

        h.get_all_by_label("Toggle auto scale")
            .next()
            .unwrap()
            .click();
        h.run();
        type_into_min(&mut h, "-3");
        assert_eq!(dialog.borrow().vmin, -3.0);
        assert!(!dialog.borrow().vmin_auto);
    }

    /// silx `_BoundaryWidget.__editingFinished`
    /// (dialog/ColormapDialog.py:167-175) reads the field only after an edit.
    #[test]
    fn leaving_an_untouched_bound_field_keeps_the_unrounded_value() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().set_range_pinned(1.23456789, 3.0);
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .click();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(dialog.borrow().vmin, 1.23456789);
    }

    #[test]
    fn a_pinned_bound_the_log_scale_cannot_take_shows_what_it_resolves_to() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().set_range_pinned(0.0, 50.0);
        dialog.borrow_mut().normalization = Normalization::Log;
        let mut h = dialog_harness(&dialog, &[2.0, 3.0, 4.0, 100.0]);
        h.run();
        let shown = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .accesskit_node()
            .value();
        assert_eq!(shown.as_deref(), Some("2"));
        let d = dialog.borrow();
        assert_eq!(d.histogram_plot.markers[0].position().0, 2.0);
        assert_eq!(d.vmin, 0.0);
    }

    /// A dialog over `[1, 4]` whose host colormap is observable, with
    /// "Autoscale" clicked off as the edit to keep or revert.
    fn edited_dialog(
        modal: bool,
    ) -> (
        std::rc::Rc<std::cell::RefCell<ColormapDialog>>,
        std::rc::Rc<std::cell::RefCell<Colormap>>,
        egui_kittest::Harness<'static>,
    ) {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().open = true;
        dialog.borrow_mut().modal = modal;
        let cmap = std::rc::Rc::new(std::cell::RefCell::new(Colormap::autoscale(
            ColormapName::Gray,
        )));
        let (d, c) = (dialog.clone(), cmap.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 700.0))
            .build_ui(move |ui| {
                ui.allocate_space(ui.available_size());
                let source = ColormapSource {
                    pixels: Some(&[1.0, 4.0]),
                    image_width: 2,
                    points: None,
                    stats_range: None,
                    visible_bounds: None,
                    revision: 0,
                };
                d.borrow_mut()
                    .show_colormap(ui.ctx(), &mut c.borrow_mut(), &source);
            });
        h.run();
        h.get_by_label("Autoscale").click();
        h.run();
        assert!(!cmap.borrow().vmin_auto);
        (dialog, cmap, h)
    }

    #[test]
    fn escape_rejects_the_dialog() {
        for modal in [false, true] {
            let (dialog, cmap, mut h) = edited_dialog(modal);
            h.key_press(egui::Key::Escape);
            h.run();
            assert!(!dialog.borrow().open, "modal {modal}");
            assert!(cmap.borrow().vmin_auto, "modal {modal}");
        }
    }

    #[test]
    fn a_modal_dialog_keeps_escape_from_the_embedded_dialog() {
        let modal = std::rc::Rc::new(std::cell::RefCell::new(Some(
            crate::widget::detached::Modal::open(),
        )));
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().open = true;
        let (d, m) = (dialog.clone(), modal.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 700.0))
            .build_ui(move |ui| {
                ui.allocate_space(ui.available_size());
                let mut cmap = Colormap::autoscale(ColormapName::Gray);
                d.borrow_mut()
                    .show_colormap(ui.ctx(), &mut cmap, &ColormapSource::default());
                if let Some(modal) = m.borrow().as_ref() {
                    let id = egui::Id::unique("modal");
                    let size = egui::vec2(100.0, 80.0);
                    crate::widget::detached::show_modal_detached(
                        ui.ctx(),
                        modal.id(),
                        id,
                        "Modal",
                        size,
                        None,
                        |_| {},
                    );
                }
            });
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(dialog.borrow().open);

        modal.borrow_mut().take();
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!dialog.borrow().open);
    }

    #[test]
    fn escape_outside_a_non_modal_embedded_dialog_is_not_its_own() {
        let (dialog, cmap, mut h) = edited_dialog(false);
        let at = egui::pos2(2.0, 698.0);
        h.drag_at(at);
        h.drop_at(at);
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(dialog.borrow().open);
        assert!(!cmap.borrow().vmin_auto);
    }

    #[test]
    fn closing_the_window_rejects_only_a_modal_dialog() {
        for modal in [false, true] {
            let (dialog, cmap, mut h) = edited_dialog(modal);
            h.input_mut()
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
            h.step();
            assert!(!dialog.borrow().open, "modal {modal}");
            assert_eq!(cmap.borrow().vmin_auto, modal, "modal {modal}");
        }
    }

    /// silx's display-mode toolbar: two exclusive icon actions with the silx
    /// tooltips (`colormap-range` / `colormap-histogram`).
    #[test]
    fn display_mode_is_two_icon_actions_with_silx_tooltips() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        let range = "Display the data range within the colormap range.";
        let histo = "Display the data histogram within the colormap range.";
        h.get_by_label_contains(histo).click();
        h.run();
        assert_eq!(dialog.borrow().display_mode(), DisplayMode::Histogram);
        h.get_by_label_contains(range).click();
        h.run();
        assert_eq!(dialog.borrow().display_mode(), DisplayMode::Range);
        assert!(h.query_by_label("Histogram").is_none(), "no text toggle");
    }

    /// silx `_syncScaleToButtonsEnabled`: the group needs an editable colormap.
    #[test]
    fn fixed_scale_row_needs_an_editable_colormap() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut locked = Colormap::autoscale(ColormapName::Gray);
        locked.set_editable(false);
        dialog.borrow_mut().set_colormap(&locked);
        dialog.borrow_mut().open = true;
        let mut cmap = locked.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 700.0))
            .build_ui(move |ui| {
                let source = ColormapSource {
                    pixels: Some(&[1.0, 2.0, 3.0, 4.0]),
                    image_width: 2,
                    points: None,
                    stats_range: None,
                    visible_bounds: Some((0.0, 2.0, 0.0, 2.0)),
                    revision: 0,
                };
                dialog
                    .borrow_mut()
                    .show_colormap(ui.ctx(), &mut cmap, &source);
            });
        h.run();
        assert!(h.query_by_label("Visible Area").is_none());
    }

    /// silx `ColormapDialog` labels the first row "Colormap:".
    #[test]
    fn colormap_row_is_labelled_colormap() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let h = dialog_harness(&dialog, &[1.0, 2.0]);
        assert!(h.query_by_label("Colormap:").is_some());
        assert!(h.query_by_label("Name:").is_none());
    }

    /// silx normalization combo: Linear, Gamma correction, Arcsinh,
    /// Logarithmic, Square root (`ColormapDialog.__init__`).
    #[test]
    fn normalization_combo_lists_the_silx_names_in_order() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0]);
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .nth(1)
            .expect("normalization combo")
            .click();
        h.run();
        let ys: Vec<f32> = [
            "Linear",
            "Gamma correction",
            "Arcsinh",
            "Logarithmic",
            "Square root",
        ]
        .iter()
        .map(|l| {
            h.get_all_by_label(l)
                .last()
                .unwrap_or_else(|| panic!("{l} missing"))
                .rect()
                .min
                .y
        })
        .collect();
        assert!(ys.windows(2).all(|w| w[0] < w[1]), "order: {ys:?}");
    }

    /// silx `_AutoscaleModeComboBox.DATA`: Min/max, Mean±3std, Percentile.
    #[test]
    fn autoscale_mode_combo_uses_the_silx_labels() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0]);
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .nth(2)
            .expect("autoscale mode combo")
            .click();
        h.run();
        // The combo shows the current mode, so "Min/max" is there twice: the
        // combo itself and its list entry.
        assert_eq!(h.query_all_by_label("Min/max").count(), 2);
        assert!(h.query_by_label("Mean±3std").is_some());
        assert!(h.query_by_label("Percentile").is_some());
    }

    /// silx `ColormapPercentilesWidget`: one integer saturation `S` stands
    /// for the symmetric pair `((100 - S) / 2, 100 - (100 - S) / 2)`, and
    /// shows `int(high - low)` for the pair of the colormap.
    #[test]
    fn percentiles_are_edited_as_one_saturation() {
        let mut d = ColormapDialog::new();
        assert_eq!(d.saturation(), 98, "default percentiles (1, 99)");
        d.set_saturation(90);
        assert_eq!(d.colormap.autoscale_percentiles, (5.0, 95.0));
        assert_eq!(d.saturation(), 90);
        d.colormap.autoscale_percentiles = (2.5, 99.0);
        assert_eq!(d.saturation(), 96, "int(96.5), as silx truncates");
    }

    /// silx `_AutoScaleButton`: "Autoscale" is checked when both bounds
    /// autoscale; toggling it sets both, and un-checking pins what was shown.
    #[test]
    fn autoscale_button_toggles_both_bounds() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        h.get_by_label("Autoscale").click();
        h.run();
        {
            let d = dialog.borrow();
            assert!(!d.vmin_auto && !d.vmax_auto);
            assert_eq!((d.vmin, d.vmax), (1.0, 4.0));
        }
        h.get_by_label("Autoscale").click();
        h.run();
        let d = dialog.borrow();
        assert!(d.vmin_auto && d.vmax_auto);
    }

    /// silx always lists the autoscale mode and the percentiles; they stay
    /// when both bounds are pinned (the mode is the colormap's own setting).
    #[test]
    fn autoscale_mode_stays_listed_with_pinned_bounds() {
        use egui_kittest::kittest::Queryable;
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        dialog.borrow_mut().set_range_pinned(1.0, 2.0);
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(
            h.get_all_by_role(egui::accesskit::Role::ComboBox).count(),
            3
        );
        dialog.borrow_mut().colormap.autoscale_mode = AutoscaleMode::Percentile;
        let h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        assert!(
            h.query_by_role(egui::accesskit::Role::Slider).is_some(),
            "percentile slider"
        );
    }

    /// silx `_updateResetButton`: Reset is enabled only once the colormap
    /// differs from the stored state.
    #[test]
    fn reset_is_enabled_only_when_the_colormap_changed() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
        let mut h = dialog_harness(&dialog, &[1.0, 2.0, 3.0, 4.0]);
        assert!(h.get_by_label("Reset").accesskit_node().is_disabled());
        dialog.borrow_mut().set_range_pinned(2.0, 3.0);
        h.run();
        assert!(!h.get_by_label("Reset").accesskit_node().is_disabled());
    }

    /// silx `_syncScaleToButtonsEnabled`: the "Fixed scale on:" row shows only
    /// when an item gives the buttons something to scale to.
    #[test]
    fn fixed_scale_row_needs_an_item_to_scale_to() {
        use egui_kittest::kittest::Queryable;
        let show = |pixels: Option<&'static [f64]>, bounds| -> (bool, bool) {
            let dialog = std::rc::Rc::new(std::cell::RefCell::new(ColormapDialog::new()));
            dialog.borrow_mut().open = true;
            let mut cmap = Colormap::autoscale(ColormapName::Gray);
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(500.0, 700.0))
                .build_ui(move |ui| {
                    let source = ColormapSource {
                        pixels,
                        image_width: 2,
                        points: None,
                        stats_range: None,
                        visible_bounds: bounds,
                        revision: 0,
                    };
                    dialog
                        .borrow_mut()
                        .show_colormap(ui.ctx(), &mut cmap, &source);
                });
            h.run();
            (
                h.query_by_label("Fixed scale on:").is_some(),
                h.query_by_label("Visible Area").is_some(),
            )
        };
        let px: &'static [f64] = &[1.0, 2.0, 3.0, 4.0];
        let bounds = Some((0.0, 2.0, 0.0, 2.0));
        assert_eq!(show(Some(px), bounds), (true, true));
        // The `QFormLayout` label is its own widget: only the buttons hide.
        assert_eq!(show(Some(px), None), (true, false), "no view rectangle");
        assert_eq!(show(None, bounds), (true, false), "no image");
    }

    /// silx `_updateDisplayMode` draws the range bar from `setDataRange`
    /// alone, with no data or histogram behind it.
    #[test]
    fn range_bar_needs_only_the_data_range() {
        let mut d = ColormapDialog::new();
        d.set_data_range(Some([0.0, 1.0, 10.0]));
        assert_eq!(d.displayed_bins(), Some((vec![1], vec![0.0, 10.0])));
        d.normalization = Normalization::Log;
        assert_eq!(d.displayed_bins(), Some((vec![1], vec![1.0, 10.0])));
    }
}
