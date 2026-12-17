use egui::Color32;
use egui_wgpu::RenderState;

use crate::core::backend::ItemHandle;
use crate::core::color::ItemColor;
use crate::core::plot::{DataMargins, PlotId};
use crate::core::roi::Roi;
use crate::core::transform::YAxis;
use crate::render::gpu_curve::CurveData;
use crate::widget::detached::{DetachedWindow, show_detached};
use crate::widget::high_level::{
    Plot1D, ProfileMethod, aligned_profile_values, free_line_profile, line_profile_band,
    rect_profile_values,
};

/// Python-style `%g` formatting of a profile-title coordinate — silx uses `%g`
/// throughout `_lineProfileTitle`/`createProfile`: 6 significant digits, with
/// trailing zeros and a bare trailing dot stripped, and scientific notation
/// outside `[1e-4, 1e6)`. Integer-valued coords render without a decimal point
/// (e.g. `3`, `-2`).
pub(crate) fn format_g(v: f64) -> String {
    crate::widget::stats_widget::format_g_python(v, 6)
}

/// `%+g`: [`format_g`] with an explicit sign — silx `{b:+g}` for a diagonal
/// line's intercept.
pub(crate) fn format_g_signed(v: f64) -> String {
    let sign = if v < 0.0 { '-' } else { '+' };
    format!("{sign}{}", format_g(v.abs()))
}

/// Fill `{xlabel}`/`{ylabel}` tokens with the source plot's axis labels,
/// falling back to `"X"`/`"Y"` when a label is empty — silx `_relabelAxes`
/// (`tools/profile/rois.py:53-65`). The source plot supplies the real
/// fallbacks in practice (a [`Plot2D`](crate::widget::high_level::Plot2D)
/// image plot carries `"Columns"`/`"Rows"`).
pub(crate) fn relabel(template: &str, x_label: &str, y_label: &str) -> String {
    let xl = if x_label.is_empty() { "X" } else { x_label };
    let yl = if y_label.is_empty() { "Y" } else { y_label };
    template.replace("{xlabel}", xl).replace("{ylabel}", yl)
}

/// The Y-axis label of a profile plot: silx `str(method).capitalize()`
/// (`rois.py:315`), i.e. the reduction method's name.
pub(crate) fn method_label(method: ProfileMethod) -> &'static str {
    match method {
        ProfileMethod::Mean => "Mean",
        ProfileMethod::Sum => "Sum",
    }
}

/// silx `_alignedFullProfile` integration band for a whole-image aligned
/// profile (`core.py:222-235`), in pixel indices under rsplot's identity image
/// geometry: the profile line at `position` on the axis of length `size`,
/// integrated over `line_width` pixels. Returns `(lo, hi)` = the reported band
/// bounds `min(area)`, `max(area) − 1` (silx `core.py:380,398`).
pub(crate) fn aligned_band(position: f64, size: u32, line_width: u32) -> (i64, i64) {
    let roi_width = i64::from(line_width.max(1)).min(i64::from(size.max(1)));
    let img_pos = position.trunc() as i64;
    let start_f = img_pos as f64 + 0.5 - roi_width as f64 / 2.0;
    let start = (start_f.trunc() as i64).clamp(0, (i64::from(size) - roi_width).max(0));
    (start, start + roi_width - 1)
}

/// The silx `_lineProfileTitle` template (`tools/profile/rois.py:68-89`) for a
/// free line from `(x0, y0)` to `(x1, y1)`, with `{xlabel}`/`{ylabel}` tokens
/// unfilled: a vertical line (`x0 == x1`), a horizontal line (`y0 == y1`), or a
/// diagonal (`y = m·x + b`).
pub(crate) fn line_title_template(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    if x0 == x1 {
        format!(
            "{{xlabel}} = {}; {{ylabel}} = [{}, {}]",
            format_g(x0),
            format_g(y0),
            format_g(y1)
        )
    } else if y0 == y1 {
        format!(
            "{{ylabel}} = {}; {{xlabel}} = [{}, {}]",
            format_g(y0),
            format_g(x0),
            format_g(x1)
        )
    } else {
        let m = (y1 - y0) / (x1 - x0);
        let b = y0 - m * x0;
        format!(
            "{{ylabel}} = {} * {{xlabel}} {}",
            format_g(m),
            format_g_signed(b)
        )
    }
}

/// The silx `createProfile` title + X-label templates for a free-line image
/// profile (`core.py:405-563`), replicating [`free_line_profile`]'s
/// aligned/general ordering so the title matches the plotted coordinates.
/// Endpoints are `(col, row)` pixel coords (`start`/`end` of a [`Roi::Line`]);
/// `origin`/`scale` map the ordered pixel endpoints back to the plot coordinates
/// the title reports (silx `core.py:520-523`).
pub(crate) fn line_profile_desc_in(
    start: (f64, f64),
    end: (f64, f64),
    origin: (f64, f64),
    scale: (f64, f64),
) -> (String, String) {
    let (sc, sr) = start;
    let (ec, er) = end;
    let plot = |col: f64, row: f64| (col * scale.0 + origin.0, row * scale.1 + origin.1);
    let aligned =
        (sr.trunc() as i64) == (er.trunc() as i64) || (sc.trunc() as i64) == (ec.trunc() as i64);
    if !aligned {
        // Diagonal: order by column then row (silx `core.py:467-470`).
        let (mut a, mut b) = ((sc, sr), (ec, er));
        if a.0 > b.0 || (a.0 == b.0 && a.1 > b.1) {
            std::mem::swap(&mut a, &mut b);
        }
        let (x0, y0) = plot(a.0, a.1);
        let (x1, y1) = plot(b.0, b.1);
        (line_title_template(x0, y0, x1, y1), "{xlabel}".to_string())
    } else {
        // Aligned: integer pixel indices, ordered per component.
        let mut s = (sr.trunc() as i64, sc.trunc() as i64); // (row, col)
        let mut e = (er.trunc() as i64, ec.trunc() as i64);
        if s.0 > e.0 || s.1 > e.1 {
            std::mem::swap(&mut s, &mut e);
        }
        let (x0, y0) = plot(s.1 as f64, s.0 as f64);
        let (x1, y1) = plot(e.1 as f64, e.0 as f64);
        if s.1 == e.1 {
            // Column-aligned (vertical line): x constant, y ranges.
            (
                format!(
                    "{{xlabel}} = {}; {{ylabel}} = [{}, {}]",
                    format_g(x0),
                    format_g(y0),
                    format_g(y1)
                ),
                "{ylabel}".to_string(),
            )
        } else {
            // Row-aligned (horizontal line): y constant, x ranges.
            (
                format!(
                    "{{ylabel}} = {}; {{xlabel}} = [{}, {}]",
                    format_g(y0),
                    format_g(x0),
                    format_g(x1)
                ),
                "{xlabel}".to_string(),
            )
        }
    }
}

fn line_profile_desc(start: (f64, f64), end: (f64, f64)) -> (String, String) {
    line_profile_desc_in(start, end, (0.0, 0.0), (1.0, 1.0))
}

/// The silx `createProfile` title + X-label templates (`{xlabel}`/`{ylabel}`
/// tokens unfilled) for the image profile `roi` at band `line_width`, over a
/// `width`×`height` image under rsplot's identity geometry. Returns `None` for
/// a ROI kind that yields no profile (matching [`profiles_for_roi`]).
fn image_profile_desc(
    roi: &Roi,
    width: u32,
    height: u32,
    line_width: u32,
) -> Option<(String, String)> {
    match roi {
        Roi::HRange { y } => {
            let (lo, hi) = aligned_band((y.0 + y.1) / 2.0, height, line_width);
            let title = if line_width <= 1 {
                format!("{{ylabel}} = {lo}")
            } else {
                format!("{{ylabel}} = [{lo}, {hi}]")
            };
            Some((title, "{xlabel}".to_string()))
        }
        Roi::VRange { x } => {
            let (lo, hi) = aligned_band((x.0 + x.1) / 2.0, width, line_width);
            let title = if line_width <= 1 {
                format!("{{xlabel}} = {lo}")
            } else {
                format!("{{xlabel}} = [{lo}, {hi}]")
            };
            Some((title, "{ylabel}".to_string()))
        }
        Roi::Rect { y, .. } => {
            // Row band reduced along columns (silx "X" aligned width>1 form).
            let hi_row = (f64::from(height) - 1.0).max(0.0);
            let row_min = y.0.min(y.1).round().clamp(0.0, hi_row);
            let row_max = y.0.max(y.1).round().clamp(0.0, hi_row);
            Some((
                format!(
                    "{{ylabel}} = [{}, {}]",
                    format_g(row_min),
                    format_g(row_max)
                ),
                "{xlabel}".to_string(),
            ))
        }
        Roi::Line { start, end } => Some(line_profile_desc(*start, *end)),
        Roi::Cross { center } => {
            // silx renders a cross as two separate profile windows
            // (ProfileImageCrossROI: an hline + a vline sub-ROI). rsplot merges
            // both curves into one window, so the title names the crossing
            // pixel and the X label follows the horizontal (column) sub-profile.
            let (cx, cy) = *center;
            Some((
                format!(
                    "{{xlabel}} = {}; {{ylabel}} = {}",
                    format_g(cx.trunc()),
                    format_g(cy.trunc())
                ),
                "{xlabel}".to_string(),
            ))
        }
        _ => None,
    }
}

/// The self-describing labels of a profile plot — silx `*ProfileData`'s
/// `title`/`xLabel`/`yLabel`, already relabeled from the source plot. Passed to
/// [`ProfileWindow::set_profile_curve`] for a precomputed profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileLabels {
    /// Profile-plot title (silx `profileName`).
    pub title: String,
    /// Profile X-axis label.
    pub x_label: String,
    /// Profile Y-axis label.
    pub y_label: String,
}

/// A single named profile curve extracted from a profile ROI: a legend label, a
/// draw color, and the `(x, y)` samples. A line/range/rect ROI yields one of
/// these; a [`Roi::Cross`] yields two (silx `ProfileImageCrossROI`'s horizontal
/// and vertical sub-profiles), which is why extraction returns a `Vec`.
struct ProfileCurve {
    label: &'static str,
    color: ItemColor,
    x: Vec<f64>,
    y: Vec<f64>,
}

/// The horizontal full-row profile `(x, y)` through image `row` (silx
/// `ProfileImageHorizontalLineROI` / `_alignedFullProfile`): `x` is the column
/// index, `y` the band reduction over `line_width` rows centered on `row`. The
/// caller attaches a label/color to wrap it into a [`ProfileCurve`].
fn horizontal_profile_xy(
    width: u32,
    height: u32,
    data: &[f32],
    row: f64,
    line_width: u32,
    method: ProfileMethod,
) -> Option<(Vec<f64>, Vec<f64>)> {
    aligned_profile_values(width, height, data, row, line_width, true, method)
        .ok()
        .map(|y| {
            let x = (0..width as usize).map(|i| i as f64).collect();
            (x, y)
        })
}

/// The vertical full-column profile `(x, y)` through image `col` (silx
/// `ProfileImageVerticalLineROI`): `x` is the row index, `y` the band reduction
/// over `line_width` columns centered on `col`.
fn vertical_profile_xy(
    width: u32,
    height: u32,
    data: &[f32],
    col: f64,
    line_width: u32,
    method: ProfileMethod,
) -> Option<(Vec<f64>, Vec<f64>)> {
    aligned_profile_values(width, height, data, col, line_width, false, method)
        .ok()
        .map(|y| {
            let x = (0..height as usize).map(|i| i as f64).collect();
            (x, y)
        })
}

/// Compute the named profile curve(s) for `roi` over a row-major image,
/// integrating a band of `line_width` pixels and reducing it with `method`
/// (silx `ProfileToolButtons` line-width + mean/sum). Returns an empty `Vec` for
/// ROI kinds that have no profile. Pure dispatch over the tested profile
/// extractors:
///
/// - [`Roi::Line`] -> [`line_profile_band`] (bilinear band, silx
///   `BilinearImage.profile_line`).
/// - [`Roi::Rect`] -> [`rect_profile_values`] reduced along the columns.
/// - [`Roi::HRange`] / [`Roi::VRange`] -> [`aligned_profile_values`] centered on
///   the range's midpoint with `line_width` as the integration band (silx
///   `_alignedFullProfile`; `int(position)` placement). `line_width == 1`,
///   `Mean` reproduces the single-row/column average.
/// - [`Roi::Cross`] -> **two** curves, the horizontal row-profile and the
///   vertical column-profile through the cross center, shown simultaneously
///   (silx `ProfileImageCrossROI`, which manages an `hline` + `vline` sub-ROI).
fn profiles_for_roi(
    width: u32,
    height: u32,
    data: &[f32],
    roi: &Roi,
    line_width: u32,
    method: ProfileMethod,
) -> Vec<ProfileCurve> {
    match roi {
        Roi::Line { start, end } => {
            free_line_profile(width, height, data, *start, *end, line_width, method)
                .ok()
                .map(|(x, y)| ProfileCurve {
                    label: "profile",
                    color: Color32::YELLOW.into(),
                    x,
                    y,
                })
                .into_iter()
                .collect()
        }
        Roi::Rect { x, y } => {
            rect_profile_values(width, height, data, (x.0, x.1, y.0, y.1), true, method)
                .ok()
                .map(|(x, y)| ProfileCurve {
                    label: "profile",
                    color: Color32::YELLOW.into(),
                    x,
                    y,
                })
                .into_iter()
                .collect()
        }
        Roi::HRange { y } => {
            let row = (y.0 + y.1) / 2.0;
            horizontal_profile_xy(width, height, data, row, line_width, method)
                .map(|(x, y)| ProfileCurve {
                    label: "profile",
                    color: Color32::YELLOW.into(),
                    x,
                    y,
                })
                .into_iter()
                .collect()
        }
        Roi::VRange { x } => {
            let col = (x.0 + x.1) / 2.0;
            vertical_profile_xy(width, height, data, col, line_width, method)
                .map(|(x, y)| ProfileCurve {
                    label: "profile",
                    color: Color32::YELLOW.into(),
                    x,
                    y,
                })
                .into_iter()
                .collect()
        }
        // Cross profile: extract both the horizontal (row through cy) and
        // vertical (column through cx) full profiles and show them together,
        // mirroring silx `ProfileImageCrossROI` (two sub-ROIs, one window).
        Roi::Cross { center } => {
            let (cx, cy) = *center;
            let h =
                horizontal_profile_xy(width, height, data, cy, line_width, method).map(|(x, y)| {
                    ProfileCurve {
                        label: "h profile",
                        color: Color32::YELLOW.into(),
                        x,
                        y,
                    }
                });
            let v =
                vertical_profile_xy(width, height, data, cx, line_width, method).map(|(x, y)| {
                    ProfileCurve {
                        label: "v profile",
                        color: Color32::from_rgb(0, 200, 255).into(),
                        x,
                        y,
                    }
                });
            [h, v].into_iter().flatten().collect()
        }
        _ => Vec::new(),
    }
}

/// silx `ProfileImageDirectedLineROI.computeProfile`: the bilinear band
/// profile from `start` to `end` as drawn, over the distance from `start`.
/// A zero-length line has no profile.
fn directed_line_curves(
    src: &ProfileSource,
    start: (f64, f64),
    end: (f64, f64),
    line_width: u32,
    method: ProfileMethod,
) -> Vec<ProfileCurve> {
    if start == end {
        return Vec::new();
    }
    let Ok((_, y)) = line_profile_band(
        src.width,
        src.height,
        &src.data,
        (start.0 - 0.5, start.1 - 0.5),
        (end.0 - 0.5, end.1 - 0.5),
        line_width,
        method,
    ) else {
        return Vec::new();
    };
    let size = (end.0 - start.0).hypot(end.1 - start.1);
    let last = y.len().saturating_sub(1).max(1) as f64;
    let x = (0..y.len()).map(|i| size * i as f64 / last).collect();
    vec![ProfileCurve {
        label: "profile",
        color: Color32::YELLOW.into(),
        x,
        y,
    }]
}

/// The image + ROI the current profile was extracted from, retained so the
/// profile recomputes when the line width, reduction method, or image data
/// change — not only during a fresh drag. Mirrors silx `ProfileManager`, which
/// recomputes on item DATA/POSITION change and on `setProfileMethod`/
/// `setProfileLineWidth` (`manager.py:936-944`, `rois.py:238-257`). `None` until
/// the first image-ROI [`ProfileWindow::update_profile`]; cleared by the
/// precomputed-curve path so a later width/method edit never re-derives a stale
/// image ROI over a scatter/stack profile.
struct ProfileSource {
    width: u32,
    height: u32,
    data: Vec<f32>,
    roi: Roi,
}

/// A window widget to display the 1D profile of an image based on an ROI.
pub struct ProfileWindow {
    plot: Plot1D,
    /// The retained image + ROI the profile was last extracted from (see
    /// [`ProfileSource`]); drives width/method/data-change recompute.
    source: Option<ProfileSource>,
    /// Handles of the live profile curves. One for a line/range/rect ROI; two
    /// for a cross ROI (the horizontal and vertical sub-profiles). Rebuilt when
    /// the curve count changes between updates (silx `ProfileImageCrossROI`).
    /// Each keeps its colour: an unset one draws in [`Self::data_foreground`].
    curve_handles: Vec<(ItemHandle, ItemColor)>,
    /// The plot's data foreground the unset curve colours were last drawn in.
    data_foreground: Color32,
    window: DetachedWindow,
    open: bool,
    /// Band width in pixels for the profile integration (silx
    /// `ProfileToolButton` line width); `1` is a single-pixel line.
    line_width: u32,
    /// Band reduction: average (silx default) or sum (silx
    /// `ProfileOptionToolButton` method).
    method: ProfileMethod,
    /// The source plot's X/Y axis labels, threaded in by [`update_profile`] so
    /// the computed title/axis labels relabel `{xlabel}`/`{ylabel}` from the
    /// originating image plot (silx `_relabelAxes`). Default `"Columns"`/
    /// `"Rows"` matches a [`Plot2D`](crate::widget::high_level::Plot2D).
    src_x_label: String,
    src_y_label: String,
    /// Whether the window draws its own width/method row.
    options_shown: bool,
    /// Whether a line ROI is profiled start to end with the X axis as the
    /// distance along it (silx `ProfileImageDirectedLineROI`).
    directed: bool,
}

/// silx `ProfileWindow.__init__` titles every profile window "Profile window".
pub(crate) const WINDOW_TITLE: &str = "Profile window";

impl ProfileWindow {
    /// Create a new ProfileWindow with a backing Plot1D.
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        let mut plot = Plot1D::new(render_state, plot_id);
        plot.set_graph_title("Profile");
        // silx `ProfileWindow.createPlot1D`: `setDataMargins(yMinMargin=0.1, yMaxMargin=0.1)`.
        plot.plot_mut().set_data_margins(DataMargins {
            y_min: 0.1,
            y_max: 0.1,
            ..DataMargins::default()
        });

        let data_foreground = plot.data_foreground_color();
        Self {
            plot,
            source: None,
            curve_handles: Vec::new(),
            data_foreground,
            // silx: Qt's default size for the window's `Plot1D`.
            window: DetachedWindow::new(
                egui::Id::unique(plot_id).with("profile_window"),
                egui::vec2(640.0, 536.0),
            ),
            open: false,
            line_width: 1,
            method: ProfileMethod::Mean,
            src_x_label: "Columns".to_string(),
            src_y_label: "Rows".to_string(),
            options_shown: true,
            directed: false,
        }
    }

    /// Whether the window draws its own width/method row. A host whose
    /// toolbar edits them (`Plot2D`, silx `ProfileRoiEditorAction`) hides it.
    pub fn options_shown(&self) -> bool {
        self.options_shown
    }

    /// Whether line ROIs are profiled as silx's directed line.
    pub fn line_directed(&self) -> bool {
        self.directed
    }

    /// Profile line ROIs start to end, X being the distance along the line
    /// (silx `ProfileImageDirectedLineROI`), and recompute.
    pub fn set_line_directed(&mut self, directed: bool) {
        self.directed = directed;
        self.recompute();
    }

    /// Show or hide the window's own width/method row.
    pub fn set_options_shown(&mut self, shown: bool) {
        self.options_shown = shown;
    }

    /// The current profile band width in pixels (silx `ProfileToolButton`).
    pub fn line_width(&self) -> u32 {
        self.line_width
    }

    /// Set the profile band width in pixels (clamped to at least 1) and
    /// recompute the profile from the retained source (silx
    /// `setProfileLineWidth` -> `invalidateProfile`). A no-op recompute when no
    /// image-ROI source is retained.
    pub fn set_line_width(&mut self, width: u32) {
        self.line_width = width.max(1);
        self.recompute();
    }

    /// The current band reduction method (silx `ProfileOptionToolButton`).
    pub fn method(&self) -> ProfileMethod {
        self.method
    }

    /// Set the band reduction method (mean vs sum) and recompute the profile
    /// from the retained source (silx `setProfileMethod` -> `invalidateProfile`).
    /// A no-op recompute when no image-ROI source is retained.
    pub fn set_method(&mut self, method: ProfileMethod) {
        self.method = method;
        self.recompute();
    }

    /// The profile curve `y`-values the retained image-ROI source currently
    /// produces at the active line width and method — one entry per curve
    /// ([`Roi::Cross`] yields two). Empty when no image-ROI source is retained
    /// (before the first drag, or after a precomputed-curve profile). Lets a
    /// caller/test confirm that a width/method/data change flows into the
    /// profile without a fresh drag (the R2-4 recompute contract).
    pub fn active_profile_values(&self) -> Vec<Vec<f64>> {
        match &self.source {
            Some(src) => self.curves_for(src).into_iter().map(|c| c.y).collect(),
            None => Vec::new(),
        }
    }

    /// The legends of the curves the window shows, in draw order.
    pub fn curve_legends(&self) -> Vec<String> {
        self.curve_handles
            .iter()
            .filter_map(|&(h, _)| self.plot.item_legend(h).map(str::to_string))
            .collect()
    }

    /// Is the window currently open?
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Forget the retained profile and remove its curves, leaving the window
    /// open and empty (silx `ProfileWindow.setProfile(None)`).
    pub fn clear(&mut self) {
        self.source = None;
        for (handle, _) in self.curve_handles.drain(..) {
            self.plot.remove(handle);
        }
    }

    /// Where the user last left the window, as its outer position and client
    /// size (silx `ProfileManager._previousWindowGeometry`).
    pub fn remembered_geometry(&self) -> Option<egui::Rect> {
        self.window.remembered_geometry()
    }

    /// Reopen with `geometry` instead of at the default size beside the main
    /// window; a manager hands the last closed window's geometry to the next
    /// one (silx `initProfileWindow`, tools/profile/manager.py:1025-1028).
    pub fn set_remembered_geometry(&mut self, geometry: Option<egui::Rect>) {
        self.window.set_remembered_geometry(geometry);
    }

    /// Open or close the window.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Re-calculate and update the profile curve based on the given ROI, using
    /// the current line width and reduction method. Retains `(data, roi)` as the
    /// active `ProfileSource` so subsequent width/method edits and
    /// [`refresh_image`](Self::refresh_image) calls recompute from it.
    /// `x_label`/`y_label` are the source image plot's axis labels, used to
    /// relabel the computed profile title/axes (silx `_relabelAxes`); an empty
    /// label falls back to `"X"`/`"Y"`.
    pub fn update_profile(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        roi: &Roi,
        x_label: &str,
        y_label: &str,
    ) {
        self.src_x_label = x_label.to_string();
        self.src_y_label = y_label.to_string();
        self.source = Some(ProfileSource {
            width,
            height,
            data: data.to_vec(),
            roi: roi.clone(),
        });
        self.recompute();
    }

    /// Replace the retained image data (keeping the active ROI) and recompute —
    /// the host calls this when its image changes while a profile is open (silx
    /// recompute on item DATA change, `manager.py:936-944`). A no-op when no
    /// profile ROI has been drawn yet, so hosts may call it unconditionally on
    /// every image update.
    pub fn refresh_image(&mut self, width: u32, height: u32, data: &[f32]) {
        let Some(src) = self.source.as_mut() else {
            return;
        };
        src.width = width;
        src.height = height;
        src.data = data.to_vec();
        self.recompute();
    }

    /// The curves of `src` at the current width, method and line direction.
    fn curves_for(&self, src: &ProfileSource) -> Vec<ProfileCurve> {
        if self.directed
            && let Roi::Line { start, end } = &src.roi
        {
            return directed_line_curves(src, *start, *end, self.line_width, self.method);
        }
        profiles_for_roi(
            src.width,
            src.height,
            &src.data,
            &src.roi,
            self.line_width,
            self.method,
        )
    }

    /// Re-extract the profile curve(s) from the retained [`ProfileSource`] with
    /// the current line width and method, and push them to the plot. The single
    /// recompute path for the image-ROI profile: shared by
    /// [`update_profile`](Self::update_profile),
    /// [`refresh_image`](Self::refresh_image), and the in-window width/method
    /// edits. No-op when no source is retained.
    fn recompute(&mut self) {
        let Some(src) = self.source.as_ref() else {
            return;
        };
        let (w, h, roi) = (src.width, src.height, src.roi.clone());
        let curves = self.curves_for(src);
        // Self-describing title + axis labels (silx `createProfile` +
        // `computeProfile`): relabel `{xlabel}`/`{ylabel}` from the source plot,
        // append silx's `; width = %d`, and set the Y label to the method name.
        if let Some((title_tpl, mut xlabel_tpl)) = image_profile_desc(&roi, w, h, self.line_width) {
            if self.directed && matches!(roi, Roi::Line { .. }) {
                xlabel_tpl = "√({xlabel}²+{ylabel}²)".to_string();
            }
            let title = format!(
                "{}; width = {}",
                relabel(&title_tpl, &self.src_x_label, &self.src_y_label),
                self.line_width
            );
            let xlabel = relabel(&xlabel_tpl, &self.src_x_label, &self.src_y_label);
            self.plot.set_graph_title(title);
            self.plot.set_graph_x_label(xlabel);
            self.plot
                .set_graph_y_label(method_label(self.method), YAxis::Left);
        }
        self.set_curves(curves);
    }

    /// Display a single precomputed `(x, y)` profile curve, for tool bars whose
    /// profile is sampled directly rather than re-derived from an image + ROI
    /// (silx `ScatterProfileToolBar` / `Profile3DToolBar`, whose profiles come
    /// from [`crate::core::scatter_viz::scatter_line_profile`] / a stack
    /// reduction). `label` names the curve in the legend; `color` is its stroke.
    /// `labels` are the already-computed, already-relabeled profile-plot
    /// descriptions (silx `CurveProfileData.title`/`xLabel`/`yLabel`) — see
    /// [`ProfileRoi::compute_scatter`]. An empty `x` is ignored (the previous
    /// profile stays shown).
    ///
    /// [`ProfileRoi::compute_scatter`]: crate::widget::profile_manager::ProfileRoi::compute_scatter
    pub fn set_profile_curve(
        &mut self,
        label: &'static str,
        color: Color32,
        x: Vec<f64>,
        y: Vec<f64>,
        labels: &ProfileLabels,
    ) {
        if x.is_empty() {
            return;
        }
        // This profile is sampled upstream, not from a retained image + ROI, so
        // drop any retained source: a later width/method edit must not re-derive
        // a stale image profile over this precomputed curve.
        self.source = None;
        self.plot.set_graph_title(labels.title.clone());
        self.plot.set_graph_x_label(labels.x_label.clone());
        self.plot
            .set_graph_y_label(labels.y_label.clone(), YAxis::Left);
        self.set_curves(vec![ProfileCurve {
            label,
            color: color.into(),
            x,
            y,
        }]);
    }

    /// Display several precomputed curves `(legend, colour, x, y)` under one
    /// title and pair of axis labels (silx `ProfileWindow._setRgbaProfile`).
    /// An unset colour draws in the plot's data foreground.
    pub fn set_profile_curves(
        &mut self,
        curves: Vec<(&'static str, ItemColor, Vec<f64>, Vec<f64>)>,
        labels: &ProfileLabels,
    ) {
        if curves.first().is_none_or(|c| c.2.is_empty()) {
            return;
        }
        self.source = None;
        self.plot.set_graph_title(labels.title.clone());
        self.plot.set_graph_x_label(labels.x_label.clone());
        self.plot
            .set_graph_y_label(labels.y_label.clone(), YAxis::Left);
        self.set_curves(
            curves
                .into_iter()
                .map(|(label, color, x, y)| ProfileCurve { label, color, x, y })
                .collect(),
        );
    }

    /// Push `curves` into the backing [`Plot1D`] and auto-scale, the shared body
    /// of [`Self::update_profile`] and [`Self::set_profile_curve`]. An empty list
    /// leaves the current profile untouched (so a no-op extraction does not blank
    /// the window).
    fn set_curves(&mut self, curves: Vec<ProfileCurve>) {
        if curves.is_empty() {
            return;
        }

        // When the curve count changes (line/range/rect ↔ cross), drop the old
        // handles so stale curves do not linger; otherwise update in place.
        if self.curve_handles.len() != curves.len() {
            for (handle, _) in self.curve_handles.drain(..) {
                self.plot.remove(handle);
            }
        }

        for (i, c) in curves.into_iter().enumerate() {
            let color = c.color.resolve(self.data_foreground);
            if let Some(entry) = self.curve_handles.get_mut(i) {
                entry.1 = c.color;
                let curve = CurveData::new(c.x, c.y, color);
                self.plot.update_curve_data(entry.0, &curve);
            } else {
                let handle = self.plot.add_curve_with_legend(&c.x, &c.y, color, c.label);
                self.curve_handles.push((handle, c.color));
            }
        }
        // Auto-scale limits based on data.
        self.plot.reset_zoom_to_data();
    }

    /// The window's content, laid out in `ui` (silx's 640 x 536 client area):
    /// a host can embed it anywhere, and [`Self::show`] draws exactly this in
    /// its viewport. It is silx's `Plot1D` toolbar, whose options menu also
    /// holds the width/method controls (not in silx's window; its image
    /// toolbar owns them), then the plot.
    ///
    /// Each edit routes through `set_line_width`/`set_method`, which recompute
    /// the profile at once from the retained source (silx
    /// `setProfileLineWidth`/`setProfileMethod` -> `invalidateProfile`).
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // silx's `QSpinBox` shows a wider width set from code limited to its
        // range and leaves it set (tools/profile/editors.py:100-102).
        let shown = self.line_width.min(1000);
        let mut width = shown;
        let mut method = self.method;
        let options_shown = self.options_shown;
        self.plot.show_toolbar_menu_with(ui, &mut |ui| {
            if !options_shown {
                return;
            }
            crate::widget::palette::qwidget_defaults(ui);
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = crate::widget::form::body_spin_box_height(ui);
                let caption = ui.label("Width:").id;
                // silx's `QSpinBox` (tools/profile/editors.py:55-57, 66-67).
                crate::widget::form::spin_box_by(
                    ui,
                    &mut width,
                    &crate::widget::form::SpinSpec {
                        range: 1..=1000,
                        decimals: None,
                        step: |v: u32, up| {
                            if up {
                                v.saturating_add(1)
                            } else {
                                v.saturating_sub(1)
                            }
                        },
                        caption,
                        tooltip: "Line width in pixels",
                        up_label: "Increase value",
                        down_label: "Decrease value",
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Method:");
                // Not a combo box: egui holds one popup, so opening one here
                // would close the menu.
                ui.radio_value(&mut method, ProfileMethod::Mean, "Mean");
                ui.radio_value(&mut method, ProfileMethod::Sum, "Sum");
            });
        });
        // silx `setRoiData` (tools/profile/editors.py:90-94) writes both
        // editor values on either edit.
        if width != shown || method != self.method {
            self.line_width = width;
            self.method = method;
            self.recompute();
        }
        let data_foreground = self.plot.themed_data_foreground(ui.visuals());
        if data_foreground != self.data_foreground {
            self.data_foreground = data_foreground;
            for &(handle, color) in &self.curve_handles {
                if color == ItemColor::UNSET {
                    self.plot
                        .set_curve_color(handle, color.resolve(data_foreground));
                }
            }
        }
        self.plot.show(ui);
    }

    /// Show the profile in its own native OS window (a separate egui viewport).
    ///
    /// Using a viewport instead of an [`egui::Window`] lets the profile be
    /// moved anywhere on the desktop, including outside the parent application
    /// window. When it first opens it is positioned *beside* the main window
    /// (preferring the right side, then the left, then the roomier screen
    /// edge) and vertically centred on it, so it does not cover the image —
    /// mirroring silx `ProfileManager.initProfileWindow`. After that the user
    /// can drag it anywhere, and the position is restored on the next open.
    ///
    /// On backends without multi-viewport support (Wayland, Android, web) egui
    /// transparently falls back to an embedded in-app window and the placement
    /// maths is skipped because the window position is not exposed.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }

        let position = self.window.position(ctx);
        let signals = show_detached(
            ctx,
            self.window.id(),
            WINDOW_TITLE,
            self.window.size(),
            position,
            |ui| self.ui(ui),
        );
        self.window.apply_signals(&signals, &mut self.open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> ProfileWindow {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        ProfileWindow::new(&rs, 7)
    }

    #[test]
    fn window_opens_at_silx_default_size() {
        let w = window();
        assert_eq!(w.window.size(), egui::vec2(640.0, 536.0));
    }

    #[test]
    fn an_unset_curve_follows_the_data_foreground_onto_a_dark_host() {
        // silx draws the RGBA profile's level curve black on its white plot.
        let mut w = window();
        let xy = || (vec![0.0, 1.0], vec![0.0, 1.0]);
        let (x, y) = xy();
        let (rx, ry) = xy();
        w.set_profile_curves(
            vec![
                ("level", ItemColor::UNSET, x, y),
                ("red", Color32::RED.into(), rx, ry),
            ],
            &ProfileLabels::default(),
        );
        let color = |w: &ProfileWindow, i: usize| {
            w.plot
                .curve_data(w.curve_handles[i].0)
                .expect("curve")
                .color
        };
        assert_eq!(color(&w, 0), Color32::BLACK);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.ui(ui));
        h.ctx.set_visuals(egui::Visuals::dark());
        h.run();
        drop(h);
        let fg = w.plot.data_foreground_color();
        assert_ne!(fg, Color32::BLACK);
        assert_eq!(color(&w, 0), fg);
        assert_eq!(color(&w, 1), Color32::RED);
    }

    #[test]
    fn profile_axes_carry_silx_y_data_margins() {
        let w = window();
        let m = w.plot.plot().data_margins();
        assert_eq!((m.x_min, m.x_max, m.y_min, m.y_max), (0.0, 0.0, 0.1, 0.1));
    }

    #[test]
    fn window_shows_the_plot1d_toolbar() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.ui(ui));
        h.run();
        assert!(h.query_by_label("Open a fit dialog").is_some());
    }

    #[test]
    fn width_and_method_live_in_the_overflow_menu() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.ui(ui));
        h.run();
        assert!(h.query_by_label("Width:").is_none());
        h.get_by_label("Plot options").click();
        h.run();
        assert!(h.query_by_label("Width:").is_some());
    }

    /// The options are widget actions: choosing in one leaves the menu open,
    /// and a plot action closes it.
    #[test]
    fn a_click_on_an_option_leaves_the_menu_open() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        let method = std::cell::Cell::new(ProfileMethod::Mean);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                w.ui(ui);
                method.set(w.method());
            });
        h.run();
        h.get_by_label("Plot options").click();
        h.run();
        h.get_by_label("Sum").click();
        h.run();
        assert_eq!(method.get(), ProfileMethod::Sum);
        assert!(h.query_by_label("Method:").is_some());
        h.get_by_label("Pan with arrow keys").click();
        h.run();
        assert!(h.query_by_label("Method:").is_none());
    }

    /// silx's `QSpinBox` (editors.py:55-57): arrows step it within 1..1000, and
    /// a click on one leaves the menu open.
    #[test]
    fn the_width_spin_box_steps_in_the_open_menu() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        w.set_line_width(999);
        let width = std::cell::Cell::new(0);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                w.ui(ui);
                width.set(w.line_width());
            });
        h.run();
        h.get_by_label("Plot options").click();
        h.run();
        for (button, expected) in [
            ("Increase value", 1000),
            ("Increase value", 1000),
            ("Decrease value", 999),
        ] {
            h.get_by_label(button).click();
            h.run();
            assert_eq!(width.get(), expected, "{button}");
        }
    }

    #[test]
    fn a_width_over_1000_from_code_stays_until_the_user_steps_it() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        w.set_line_width(5000);
        let width = std::cell::Cell::new(0);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                w.ui(ui);
                width.set(w.line_width());
            });
        h.run();
        h.get_by_label("Plot options").click();
        h.run();
        h.get_by_label("Increase value").click();
        h.run();
        assert_eq!(width.get(), 5000);
        h.get_by_label("Decrease value").click();
        h.run();
        assert_eq!(width.get(), 999);
    }

    /// silx `setRoiData` (editors.py:90-94): a method pick writes the width
    /// the spin box shows with it.
    #[test]
    fn a_method_pick_writes_the_shown_width() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        w.set_line_width(5000);
        let written = std::cell::Cell::new((0, ProfileMethod::Mean));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                w.ui(ui);
                written.set((w.line_width(), w.method()));
            });
        h.run();
        h.get_by_label("Plot options").click();
        h.run();
        h.get_by_label("Sum").click();
        h.run();
        assert_eq!(written.get(), (1000, ProfileMethod::Sum));
    }

    #[test]
    fn the_content_fills_the_640_by_536_client_area() {
        let mut w = window();
        let used = std::cell::Cell::new(egui::Rect::NOTHING);
        let client = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 536.0));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(700.0, 600.0))
            .build_ui(|ui| {
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(client));
                w.ui(&mut c);
                used.set(c.min_rect());
            });
        h.run();
        let r = used.get();
        assert_eq!((r.min, r.max), (client.min, client.max), "{r:?}");
    }

    // A 3×3 ramp where value == row*10 + col, so band reductions are easy to
    // verify by hand.
    fn ramp_3x3() -> Vec<f32> {
        let mut v = Vec::with_capacity(9);
        for row in 0..3 {
            for col in 0..3 {
                v.push((row * 10 + col) as f32);
            }
        }
        v
    }

    #[test]
    fn profile_for_roi_hrange_width_and_method() {
        let data = ramp_3x3();
        // HRange centred on row 1: width 1, Mean -> just row 1 = [10, 11, 12].
        let curves = profiles_for_roi(
            3,
            3,
            &data,
            &Roi::HRange { y: (1.0, 1.0) },
            1,
            ProfileMethod::Mean,
        );
        assert_eq!(curves.len(), 1);
        assert_eq!(curves[0].y, vec![10.0, 11.0, 12.0]);

        // Width 3, Sum -> every column summed over all three rows:
        // col c -> (0+10+20) + c*3 = 30 + 3c = [30, 33, 36].
        let curves = profiles_for_roi(
            3,
            3,
            &data,
            &Roi::HRange { y: (1.0, 1.0) },
            3,
            ProfileMethod::Sum,
        );
        assert_eq!(curves.len(), 1);
        assert_eq!(curves[0].y, vec![30.0, 33.0, 36.0]);
    }

    #[test]
    fn profile_for_roi_cross_yields_horizontal_and_vertical_curves() {
        // A cross at (col=1, row=1) extracts BOTH the row-1 horizontal profile
        // and the col-1 vertical profile simultaneously (silx
        // ProfileImageCrossROI), width 1 / Mean = the raw line.
        let data = ramp_3x3();
        let curves = profiles_for_roi(
            3,
            3,
            &data,
            &Roi::Cross { center: (1.0, 1.0) },
            1,
            ProfileMethod::Mean,
        );
        assert_eq!(curves.len(), 2);
        // Horizontal profile = row 1 across columns: value == 10 + col.
        assert_eq!(curves[0].label, "h profile");
        assert_eq!(curves[0].y, vec![10.0, 11.0, 12.0]);
        // Vertical profile = column 1 across rows: value == row*10 + 1.
        assert_eq!(curves[1].label, "v profile");
        assert_eq!(curves[1].y, vec![1.0, 11.0, 21.0]);
    }

    #[test]
    fn profile_for_roi_returns_empty_for_unsupported_kind() {
        let data = ramp_3x3();
        assert!(
            profiles_for_roi(
                3,
                3,
                &data,
                &Roi::Point { x: 1.0, y: 1.0 },
                1,
                ProfileMethod::Mean,
            )
            .is_empty()
        );
    }

    // --- R2-6 title/label computation ---------------------------------------

    #[test]
    fn format_g_matches_python_percent_g() {
        assert_eq!(format_g(0.0), "0");
        assert_eq!(format_g(3.0), "3");
        assert_eq!(format_g(-2.0), "-2");
        assert_eq!(format_g(1.5), "1.5");
        assert_eq!(format_g(1.0 / 3.0), "0.333333");
        // Scientific outside [1e-4, 1e6): Python '%g' % 1234567 == '1.23457e+06'.
        assert_eq!(format_g(1_234_567.0), "1.23457e+06");
        // '%g' % 0.00001234 == '1.234e-05'.
        assert_eq!(format_g(0.00001234), "1.234e-05");
    }

    /// C/Python `%g` picks fixed vs exponential from the exponent after
    /// rounding to 6 significant digits.
    #[test]
    fn format_g_classifies_the_rounded_exponent() {
        assert_eq!(format_g(999_999.5), "1e+06");
        assert_eq!(format_g(0.000_099_999_95), "0.0001");
        assert_eq!(format_g(-0.0), "-0");
    }

    #[test]
    fn format_g_signed_always_carries_a_sign() {
        assert_eq!(format_g_signed(3.0), "+3");
        assert_eq!(format_g_signed(-2.5), "-2.5");
        assert_eq!(format_g_signed(0.0), "+0");
    }

    #[test]
    fn relabel_fills_tokens_and_falls_back_to_x_y() {
        assert_eq!(
            relabel("{ylabel} = 1; {xlabel} = [0, 5]", "Columns", "Rows"),
            "Rows = 1; Columns = [0, 5]"
        );
        // Empty source labels fall back to X/Y (silx `_relabelAxes`).
        assert_eq!(relabel("{xlabel} vs {ylabel}", "", ""), "X vs Y");
    }

    #[test]
    fn hrange_title_is_the_band_row_and_widens_with_line_width() {
        // Width 1 over a 3-row image at row 1: single reported row.
        assert_eq!(
            image_profile_desc(&Roi::HRange { y: (1.0, 1.0) }, 3, 3, 1),
            Some(("{ylabel} = 1".to_string(), "{xlabel}".to_string()))
        );
        // Width 3 clamps the band to rows [0, 2] (silx `_alignedFullProfile`).
        assert_eq!(
            image_profile_desc(&Roi::HRange { y: (1.0, 1.0) }, 3, 3, 3),
            Some(("{ylabel} = [0, 2]".to_string(), "{xlabel}".to_string()))
        );
    }

    #[test]
    fn vrange_title_is_the_band_column() {
        assert_eq!(
            image_profile_desc(&Roi::VRange { x: (1.0, 1.0) }, 3, 3, 1),
            Some(("{xlabel} = 1".to_string(), "{ylabel}".to_string()))
        );
    }

    #[test]
    fn rect_title_is_the_row_range_reduced_over_columns() {
        assert_eq!(
            image_profile_desc(
                &Roi::Rect {
                    x: (0.0, 2.0),
                    y: (1.0, 3.0)
                },
                5,
                5,
                1
            ),
            Some(("{ylabel} = [1, 3]".to_string(), "{xlabel}".to_string()))
        );
    }

    #[test]
    fn cross_title_names_the_crossing_pixel() {
        assert_eq!(
            image_profile_desc(&Roi::Cross { center: (2.0, 1.0) }, 5, 5, 1),
            Some((
                "{xlabel} = 2; {ylabel} = 1".to_string(),
                "{xlabel}".to_string()
            ))
        );
    }

    #[test]
    fn line_title_horizontal_vertical_and_diagonal() {
        // Row-aligned (horizontal) line at row 2 spanning columns 0..5.
        assert_eq!(
            image_profile_desc(
                &Roi::Line {
                    start: (0.0, 2.0),
                    end: (5.0, 2.0)
                },
                8,
                8,
                1
            ),
            Some((
                "{ylabel} = 2; {xlabel} = [0, 5]".to_string(),
                "{xlabel}".to_string()
            ))
        );
        // Column-aligned (vertical) line at column 3 spanning rows 1..6.
        assert_eq!(
            image_profile_desc(
                &Roi::Line {
                    start: (3.0, 1.0),
                    end: (3.0, 6.0)
                },
                8,
                8,
                1
            ),
            Some((
                "{xlabel} = 3; {ylabel} = [1, 6]".to_string(),
                "{ylabel}".to_string()
            ))
        );
        // Diagonal line (0,0)->(3,4): slope 4/3, intercept 0.
        assert_eq!(
            image_profile_desc(
                &Roi::Line {
                    start: (0.0, 0.0),
                    end: (3.0, 4.0)
                },
                8,
                8,
                1
            ),
            Some((
                "{ylabel} = 1.33333 * {xlabel} +0".to_string(),
                "{xlabel}".to_string()
            ))
        );
    }

    #[test]
    fn line_title_is_independent_of_drag_direction() {
        // Silx orders endpoints (column then row) before titling, so dragging a
        // diagonal either way yields the same title.
        let forward = image_profile_desc(
            &Roi::Line {
                start: (0.0, 0.0),
                end: (3.0, 4.0),
            },
            8,
            8,
            1,
        );
        let reversed = image_profile_desc(
            &Roi::Line {
                start: (3.0, 4.0),
                end: (0.0, 0.0),
            },
            8,
            8,
            1,
        );
        assert_eq!(forward, reversed);
    }
}
