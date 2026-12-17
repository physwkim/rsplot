//! Cursor position readout bar ported from silx
//! `gui/plot/tools/PositionInfo.py`.
//!
//! [`PositionInfo`] is a horizontal label bar showing the current cursor data
//! coordinates through a list of named converter functions
//! `(name, fn(x, y) -> Value)`. It mirrors silx `PositionInfo`
//! (PositionInfo.py:64-318):
//!
//! - The default converters display `X` and `Y` (PositionInfo.py:117).
//! - A polar converter pair (`Radius`, `Angle`) is provided as the silx
//!   documentation example (PositionInfo.py:92-94).
//! - When no cursor position is available the value fields show `"------"`
//!   (PositionInfo.py:131).
//! - Numeric converter results are formatted with `%.7g` (silx
//!   `valueToString`, PositionInfo.py:315) via [`Value::Number`]; strings
//!   show as-is and sequences comma-joined ([`Value`]).
//!
//! The pure snapping kernels (PositionInfo.py:236-292) live here:
//! [`snap_to_nearest`] / [`SNAP_THRESHOLD_DIST`] rank projected candidates by
//! pixel distance, while the silx *engage* gates — each item's `pick()` — are
//! [`pick_polyline_indices`] (the GLPlotCurve2D `±`[`PICK_OFFSET`] box pick,
//! GLPlotCurve.py:1396-1494) and [`pick_filled_histogram`] (the filled-bar
//! area pick, items/histogram.py:245-291). Candidate *selection*
//! (`SNAPPING_CURVE`/`SNAPPING_SCATTER`/`SNAPPING_ACTIVE_ONLY`/…) is
//! [`snapping_candidates`]. All are wired against a live plot by
//! [`PlotWidget::snap_cursor`](crate::widget::high_level::PlotWidget::snap_cursor),
//! which builds the [`SnapItem`] list from the plot's items, pick-gates each
//! candidate item, projects the picked vertices through the cached display
//! transform, and returns the [`Snap`]; the host then feeds `snap.data` to
//! [`PositionInfo::ui_snapped`], which reddens the labels in the no-snap state
//! (silx :200).

/// What a converter returns, mirroring the branches of silx
/// `PositionInfo.valueToString` (PositionInfo.py:306-318).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Any non-number, non-sequence result: `str(value)`, shown as-is.
    Text(String),
    /// A Python `numbers.Real` (float, int, bool): `"%.7g"`.
    Number(f64),
    /// A tuple or list: each element converted recursively, joined by `", "`.
    List(Vec<Value>),
}

impl Value {
    /// The displayed text (silx `valueToString`).
    pub fn to_text(&self) -> String {
        match self {
            Value::Text(text) => text.clone(),
            Value::Number(number) => format_value(*number),
            Value::List(items) => items
                .iter()
                .map(Value::to_text)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Value::Text(text)
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Value::Text(text.to_owned())
    }
}

macro_rules! value_from_number {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(number: $t) -> Self {
                Value::Number(f64::from(number))
            }
        }
    )*};
}
value_from_number!(f64, f32, i8, i16, i32, u8, u16, u32);

impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Value::Number(f64::from(u8::from(flag)))
    }
}

impl<V: Into<Value>> From<Vec<V>> for Value {
    fn from(items: Vec<V>) -> Self {
        Value::List(items.into_iter().map(Into::into).collect())
    }
}

impl<V: Into<Value>, const N: usize> From<[V; N]> for Value {
    fn from(items: [V; N]) -> Self {
        Value::List(items.into_iter().map(Into::into).collect())
    }
}

/// A converter mapping cursor data coordinates `(x, y)` to a [`Value`].
///
/// This is the boxed `Fn(f64, f64) -> Value` half of the silx
/// `(name, function)` converter pair (PositionInfo.py:127).
pub type Converter = Box<dyn Fn(f64, f64) -> Value>;

/// A horizontal cursor-coordinate readout bar.
///
/// Holds an ordered list of `(label, converter)` pairs. Each converter maps
/// the cursor data coordinates `(x, y)` to a display string; numeric silx
/// converters are formatted by [`Value::to_text`].
pub struct PositionInfo {
    converters: Vec<(String, Field)>,
    snapping_mode: SnappingMode,
}

/// A converter that can fail; the `Err` text is only for the caller's log,
/// the field shows `Error` (silx `except Exception`, PositionInfo.py:296).
pub type FallibleConverter = Box<dyn Fn(f64, f64) -> Result<Value, String>>;

enum Field {
    Plain(Converter),
    Fallible(FallibleConverter),
}

/// What a field shows when its converter fails (silx PositionInfo.py:298).
const ERROR_TEXT: &str = "Error";

impl Field {
    /// A panicking plain converter counts as a failure like a Python exception.
    fn eval(&self, x: f64, y: f64) -> String {
        let value = match self {
            Field::Plain(f) => {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(x, y))).ok()
            }
            Field::Fallible(f) => f(x, y).ok(),
        };
        value.map_or_else(|| ERROR_TEXT.to_owned(), |value| value.to_text())
    }
}

impl Default for PositionInfo {
    /// The silx default: `X` and `Y` columns (PositionInfo.py:117).
    fn default() -> Self {
        Self::with_xy()
    }
}

impl PositionInfo {
    /// Create a readout bar from an explicit list of converters.
    pub fn new(converters: Vec<(String, Converter)>) -> Self {
        Self {
            converters: converters
                .into_iter()
                .map(|(name, f)| (name, Field::Plain(f)))
                .collect(),
            snapping_mode: SnappingMode::DISABLED,
        }
    }

    /// The snapping mode mask (silx `getSnappingMode`); pass it to
    /// `PlotWidget::snap_cursor`.
    pub fn snapping_mode(&self) -> SnappingMode {
        self.snapping_mode
    }

    /// Set the snapping mode (silx `setSnappingMode`); `true` when it changed.
    pub fn set_snapping_mode(&mut self, mode: SnappingMode) -> bool {
        let changed = mode != self.snapping_mode;
        self.snapping_mode = mode;
        changed
    }

    /// The silx default converters: `X -> x`, `Y -> y` (PositionInfo.py:117),
    /// each formatted with `%.7g`.
    pub fn with_xy() -> Self {
        Self::new(vec![
            ("X".to_owned(), Box::new(|x: f64, _y: f64| x.into())),
            ("Y".to_owned(), Box::new(|_x: f64, y: f64| y.into())),
        ])
    }

    /// The silx documentation polar example (PositionInfo.py:92-94):
    /// `Radius -> sqrt(x*x + y*y)`, `Angle -> degrees(atan2(y, x))`, each
    /// formatted with `%.7g`.
    pub fn polar() -> Self {
        Self::new(vec![
            (
                "Radius".to_owned(),
                Box::new(|x: f64, y: f64| x.hypot(y).into()),
            ),
            (
                "Angle".to_owned(),
                Box::new(|x: f64, y: f64| y.atan2(x).to_degrees().into()),
            ),
        ])
    }

    /// Append a converter `(label, fn)` to the bar.
    pub fn push(&mut self, label: impl Into<String>, converter: Converter) {
        self.converters
            .push((label.into(), Field::Plain(converter)));
    }

    /// Append a converter that may fail; a failure shows `Error` in its field
    /// while the other fields keep their values.
    pub fn push_fallible(&mut self, label: impl Into<String>, converter: FallibleConverter) {
        self.converters
            .push((label.into(), Field::Fallible(converter)));
    }

    /// The number of converter columns.
    pub fn len(&self) -> usize {
        self.converters.len()
    }

    /// Whether the bar has no converters.
    pub fn is_empty(&self) -> bool {
        self.converters.is_empty()
    }

    /// Compute the display string for each converter at `(x, y)`.
    ///
    /// Returns one string per column. This is the pure core of [`Self::ui`];
    /// `None` cursor yields the silx empty placeholder `"------"`
    /// (PositionInfo.py:131) for every column.
    pub fn values(&self, cursor: Option<[f64; 2]>) -> Vec<String> {
        match cursor {
            None => vec![EMPTY_PLACEHOLDER.to_owned(); self.converters.len()],
            Some([x, y]) => self
                .converters
                .iter()
                .map(|(_label, field)| field.eval(x, y))
                .collect(),
        }
    }

    /// Render the readout bar: a horizontal row of `<label>: <value>` pairs.
    ///
    /// `cursor` is the current cursor position in data coordinates, or `None`
    /// when the cursor is outside the plot area (silx shows `"------"`).
    pub fn ui(&self, ui: &mut egui::Ui, cursor: Option<[f64; 2]>) {
        self.ui_with_extra(ui, cursor, true, &[]);
    }

    /// Render the readout bar, reddening the value labels when `snapped` is
    /// `false` (silx PositionInfo's "not snapped" red style, PositionInfo.py:200;
    /// the normal style is restored when the cursor snaps to a point, :288).
    ///
    /// Use with [`PlotWidget::snap_cursor`](crate::widget::high_level::PlotWidget::snap_cursor)
    /// while a [`SnappingMode`] is engaged: pass the snapped data coordinate as
    /// `cursor` (or the raw cursor when nothing snapped) and `snapped =
    /// snap.is_some()`. When snapping is *disabled*, call the plain [`Self::ui`]
    /// instead — silx only reddens once snapping is engaged but unmatched.
    pub fn ui_snapped(&self, ui: &mut egui::Ui, cursor: Option<[f64; 2]>, snapped: bool) {
        self.ui_with_extra(ui, cursor, snapped, &[]);
    }

    /// The silx status row as a bottom panel: window-grey, full width and
    /// exactly one row tall, drawn before the widget it sits under so that
    /// widget gets the rest (silx `PositionInfo` in a `QVBoxLayout` below the
    /// plot). Every widget that has the row goes through here.
    pub(crate) fn show_bar(
        &self,
        ui: &mut egui::Ui,
        background: egui::Color32,
        id: egui::Id,
        cursor: Option<[f64; 2]>,
        snapped: bool,
        extra: &[(&str, String)],
    ) {
        crate::widget::palette::with_plot_palette(ui, background, |ui| {
            // `QWidget` background, no rule and no margin (PositionInfo.py:123);
            // one `QLabel` high: `QFontMetrics.height()`.
            let font = egui::TextStyle::Body.resolve(ui.style());
            let row_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
            let fill = ui.visuals().panel_fill;
            egui::Panel::bottom(id)
                .frame(egui::Frame::NONE.fill(fill))
                .show_separator_line(false)
                .exact_size(row_height)
                .show(ui, |ui| self.columns(ui, cursor, snapped, extra));
        })
    }

    /// [`Self::ui_snapped`] with `extra` `(label, value)` columns after the
    /// converter columns, for fields that read plot state the converters
    /// cannot borrow (silx `PlotWindow` `Plot2D`'s `Data` / `Dims`).
    pub fn ui_with_extra(
        &self,
        ui: &mut egui::Ui,
        cursor: Option<[f64; 2]>,
        snapped: bool,
        extra: &[(&str, String)],
    ) {
        let background = crate::widget::palette::theme_background(ui.visuals());
        crate::widget::palette::with_plot_palette(ui, background, |ui| {
            self.columns(ui, cursor, snapped, extra)
        })
    }

    /// The labels of the bar, on the palette already set on `ui`.
    fn columns(
        &self,
        ui: &mut egui::Ui,
        cursor: Option<[f64; 2]>,
        snapped: bool,
        extra: &[(&str, String)],
    ) {
        let font = crate::widget::qt_font_metrics::text_font(
            ui.ctx(),
            &egui::TextStyle::Body.resolve(ui.style()),
        );
        let row_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
        // The labels are top-aligned, whole-pixel boxes, as in a QHBoxLayout.
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = row_height;
            ui.horizontal_top(|ui| {
                // The values opt back into selection.
                crate::widget::palette::qwidget_defaults(ui);
                // QHBoxLayout's default spacing between the labels.
                ui.spacing_mut().item_spacing.x = LAYOUT_SPACING;
                let values = self.values(cursor);
                let columns: Vec<(&str, String)> = self
                    .converters
                    .iter()
                    .map(|(label, _func)| label.as_str())
                    .zip(values)
                    .chain(extra.iter().map(|(label, value)| (*label, value.clone())))
                    .collect();
                // silx `QLabel("<b>" + name + ":</b>")` (PositionInfo.py:128).
                let bold = crate::widget::qt_font_metrics::text_font(
                    ui.ctx(),
                    &crate::widget::plot_font::bold_font_id(ui.ctx(), font.size),
                );
                // The names keep their width; the values give up what the row
                // lacks, down to `ElidedLabel`'s "..." (ElidedLabel.py:58-64).
                let names: f32 = columns
                    .iter()
                    .map(|(label, _)| name_width(ui, &bold, label))
                    .sum();
                let gaps = LAYOUT_SPACING * (2 * columns.len()).saturating_sub(1) as f32;
                let hints: Vec<f32> = columns
                    .iter()
                    .map(|(_, value)| value_box_width(ui, &font, value))
                    .collect();
                let least =
                    crate::widget::qt_font_metrics::horizontal_advance(ui.ctx(), &font, "...")
                        .ceil();
                let space = (ui.available_width() - names - gaps).floor();
                let boxes = shrink_boxes(&hints, least, space);
                for ((label, value), box_width) in columns.into_iter().zip(boxes) {
                    let text_color = ui.visuals().text_color();
                    let name = egui::RichText::new(format!("{label}:"))
                        .font(bold.clone())
                        .color(text_color);
                    qt_label(
                        ui,
                        &bold,
                        egui::vec2(name_width(ui, &bold, label), row_height),
                        |ui| {
                            ui.label(name);
                        },
                    );
                    qt_label(ui, &font, egui::vec2(box_width, row_height), |ui| {
                        let mut value = egui::RichText::new(value);
                        if !snapped {
                            value = value.color(egui::Color32::RED);
                        }
                        // Elided with the full text as the tooltip.
                        ui.add(egui::Label::new(value).truncate().selectable(true));
                    });
                }
            });
        });
    }
}

/// A `QLabel` cell of `size` (one row tall whatever egui's row height is: it
/// adds the font's line gap), with the text's baseline `ascent` of `font`
/// below the cell's top.
fn qt_label(
    ui: &mut egui::Ui,
    font: &egui::FontId,
    size: egui::Vec2,
    add: impl FnOnce(&mut egui::Ui),
) {
    let ctx = ui.ctx().clone();
    let (cell, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(cell));
    inner.add_space(crate::widget::qt_font_metrics::label_shift(&ctx, font));
    add(&mut inner);
}

/// The width of a bold field name, a whole number of pixels (`QLabel.sizeHint`).
fn name_width(ui: &egui::Ui, font: &egui::FontId, label: &str) -> f32 {
    crate::widget::qt_font_metrics::text_width(ui.ctx(), font, &format!("{label}:"))
}

fn text_width(ui: &egui::Ui, font: &egui::FontId, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::BLACK)
        .size()
        .x
}

/// `_PositionInfoLabel.sizeHint` (PositionInfo.py:36): the wider of the
/// text and `QFontMetrics.boundingRect("##############")`, as a whole number
/// of pixels.
pub(crate) fn value_box_width(ui: &egui::Ui, font: &egui::FontId, value: &str) -> f32 {
    text_width(ui, font, value)
        .max(crate::widget::qt_font_metrics::horizontal_advance(
            ui.ctx(),
            font,
            &"#".repeat(14),
        ))
        .ceil()
}

/// The value boxes in `space` pixels: `qGeomCalc` below the size hints
/// (qlayoutengine.cpp:160-185) takes equal shares off the `hints` and holds a
/// box that would pass `least`.
fn shrink_boxes(hints: &[f32], least: f32, space: f32) -> Vec<f32> {
    let mut boxes = hints.to_vec();
    let mut overdraft = hints.iter().sum::<f32>() - space;
    if overdraft <= 0.0 {
        return boxes;
    }
    let mut held = vec![false; hints.len()];
    'restart: loop {
        let mut left = held.iter().filter(|h| !**h).count();
        let mut owed = overdraft;
        for (i, &hint) in hints.iter().enumerate() {
            if held[i] {
                continue;
            }
            // The rounding remainder goes to the next box.
            let share = (owed / left as f32).round();
            owed -= share;
            left -= 1;
            boxes[i] = hint - share;
            if boxes[i] < least {
                boxes[i] = least;
                held[i] = true;
                overdraft -= hint - least;
                continue 'restart;
            }
        }
        return boxes;
    }
}

/// Gap between the layout's widgets (Qt `QHBoxLayout` default spacing).
const LAYOUT_SPACING: f32 = 6.0;

/// The silx empty-field placeholder shown when no cursor is available
/// (PositionInfo.py:131).
pub(crate) const EMPTY_PLACEHOLDER: &str = "------";

/// Format a numeric value like silx `valueToString` (`"%.7g"`,
/// PositionInfo.py:315): up to 7 significant digits, trailing zeros trimmed,
/// switching to exponential notation for very large/small magnitudes.
///
/// Non-finite values format as `"nan"` / `"inf"` like C `%g` would; we keep
/// Rust's spelling for those edge cases since silx delegates to Python's
/// `%g` which also prints `nan` / `inf`.
pub fn format_value(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value < 0.0 {
            "-inf".to_owned()
        } else {
            "inf".to_owned()
        };
    }
    crate::widget::stats_widget::format_significant(value, 7)
}

/// Snap radius in logical pixels (silx `PositionInfo.SNAP_THRESHOLD_DIST`,
/// PositionInfo.py:107).
///
/// silx scales this by the device-pixel ratio before squaring
/// (PositionInfo.py:237); a caller working in physical pixels should pass
/// `SNAP_THRESHOLD_DIST * device_pixel_ratio` as the threshold to
/// [`snap_to_nearest`].
pub const SNAP_THRESHOLD_DIST: f64 = 5.0;

pub use crate::core::curve_pick::{PICK_OFFSET, pick_polyline_indices};

/// Area-pick a filled histogram at a data-space cursor, porting
/// `Histogram.__pickFilledHistogram` (items/histogram.py:245-291): any cursor
/// between the baseline and a bar's value picks that bar's bin.
///
/// Returns the picked bin index, or `None` when the cursor is outside the
/// histogram's bounds or the bar's `[baseline, value]` band. Ported quirks:
///
/// - The bounds gate is *strict* (`xmin < x < xmax`, :258-260) against the
///   silx item bounds, whose y range always includes 0
///   (`min(0, nanmin(values))` / `max(0, nanmax(values))`, :236-243) even
///   when every count is positive.
/// - The bin is `searchsorted(edges, x, side="left") - 1` clipped to a valid
///   bin (:263-267), so a cursor exactly on an interior edge belongs to the
///   bin *left* of that edge.
/// - A downward bar (`value < baseline`) picks between `value` and
///   `baseline` (:275-281).
pub fn pick_filled_histogram(
    edges: &[f64],
    counts: &[f64],
    baseline: f64,
    x: f64,
    y: f64,
) -> Option<usize> {
    if counts.is_empty() || edges.len() != counts.len() + 1 {
        return None;
    }
    let nan_fold = |acc: (f64, f64), &v: &f64| {
        if v.is_nan() {
            acc
        } else {
            (acc.0.min(v), acc.1.max(v))
        }
    };
    let (x_min, x_max) = edges
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), nan_fold);
    let (v_min, v_max) = counts
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), nan_fold);
    let (y_min, y_max) = (v_min.min(0.0), v_max.max(0.0));
    if !(x_min < x && x < x_max && y_min < y && y < y_max) {
        return None; // Outside bounding box (histogram.py:258-260)
    }

    // numpy.searchsorted(edges, x, side="left") - 1, clipped (:263-267).
    let index = edges
        .partition_point(|&e| e < x)
        .saturating_sub(1)
        .min(counts.len() - 1);

    let value = counts[index];
    ((baseline <= value && baseline <= y && y <= value)
        || (value < baseline && value <= y && y <= baseline))
        .then_some(index)
}

/// A successful snap: the nearest candidate within the snap radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snap {
    /// Index of the snapped point: for [`snap_to_nearest`], into the candidate
    /// slice it was given; for
    /// [`PlotWidget::snap_cursor`](crate::widget::high_level::PlotWidget::snap_cursor),
    /// the vertex index within the snapped item's data arrays (a histogram's
    /// picked *bin* index, silx `result.getIndices()[0]`,
    /// PositionInfo.py:246-250).
    pub index: usize,
    /// The snapped data coordinate (the candidate's data position), to feed to
    /// [`PositionInfo::values`] in place of the raw cursor.
    pub data: [f64; 2],
}

/// Snap a cursor to the nearest candidate point, porting the inner loop of
/// silx `PositionInfo._updateStatusBar` (PositionInfo.py:236-292).
///
/// `cursor_px` and every `candidates[i].0` are positions in the same pixel
/// space; `candidates[i].1` is that point's data coordinate. Returns the
/// candidate with the smallest squared pixel distance to the cursor, provided
/// that distance is `<= threshold_px²` (silx `closestSqDistInPixels <=
/// sqDistInPixels`, :286). Candidates whose squared distance is not finite are
/// skipped (silx `numpy.isfinite` guard, :281).
///
/// `items` holds one candidate slice per picked item, in item order. Within an
/// item the first nearest candidate wins (silx `numpy.nanargmin`); across items
/// a candidate wins when it is within the live threshold, so an equally near
/// later item replaces an earlier one (silx `<=`, :286, shrinking the
/// threshold per item, :292). [`Snap::index`] counts across all `items`.
///
/// Returns `None` when nothing is within the radius — silx then leaves the
/// readout at the raw cursor and styles the labels red (:200); a `Some` result
/// is the "snapped" state that clears the style (:288).
pub fn snap_to_nearest(
    cursor_px: [f64; 2],
    items: &[&[([f64; 2], [f64; 2])]],
    threshold_px: f64,
) -> Option<Snap> {
    let mut best: Option<Snap> = None;
    let mut best_sq = threshold_px * threshold_px;
    let mut offset = 0;
    for candidates in items {
        let mut item_best: Option<(usize, f64)> = None;
        for (index, &(px, _)) in candidates.iter().enumerate() {
            let dx = px[0] - cursor_px[0];
            let dy = px[1] - cursor_px[1];
            let sq = dx * dx + dy * dy;
            if sq.is_finite() && item_best.is_none_or(|(_, b)| sq < b) {
                item_best = Some((index, sq));
            }
        }
        if let Some((index, sq)) = item_best
            && sq <= best_sq
        {
            best = Some(Snap {
                index: offset + index,
                data: candidates[index].1,
            });
            best_sq = sq;
        }
        offset += candidates.len();
    }
    best
}

/// The snapping mode bitfield — silx `PositionInfo` `SNAPPING_*` flags
/// (PositionInfo.py:322-337), combinable with `|`.
///
/// A data-kind flag ([`Self::CURVE`] and/or [`Self::SCATTER`]) selects which
/// item kinds are snap candidates; the modifiers restrict that set:
/// [`Self::ACTIVE_ONLY`] to the active item, [`Self::SYMBOLS_ONLY`] to items
/// showing a symbol. [`Self::CROSSHAIR`] gates snapping on the crosshair being
/// active (a live-cursor condition handled by the caller, not by
/// [`snapping_candidates`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SnappingMode(u8);

impl SnappingMode {
    /// No snapping (silx `SNAPPING_DISABLED`).
    pub const DISABLED: Self = Self(0);
    /// Snap only while the crosshair cursor is active (silx `SNAPPING_CROSSHAIR`).
    pub const CROSSHAIR: Self = Self(1 << 0);
    /// Restrict candidates to the active curve/scatter (silx `SNAPPING_ACTIVE_ONLY`).
    pub const ACTIVE_ONLY: Self = Self(1 << 1);
    /// Restrict candidates to items showing a symbol (silx `SNAPPING_SYMBOLS_ONLY`).
    pub const SYMBOLS_ONLY: Self = Self(1 << 2);
    /// Snap to curves (and histograms) (silx `SNAPPING_CURVE`).
    pub const CURVE: Self = Self(1 << 3);
    /// Snap to scatters (silx `SNAPPING_SCATTER`).
    pub const SCATTER: Self = Self(1 << 4);

    /// Whether every flag in `flag` is set in `self`.
    #[must_use]
    pub fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    /// The raw bits (silx integer mode value).
    #[must_use]
    pub fn bits(self) -> u8 {
        self.0
    }
}

impl std::ops::BitOr for SnappingMode {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// The kind of a plot item as seen by snapping selection — the silx `isinstance`
/// branches in `PositionInfo._updateStatusBar` (PositionInfo.py:217-246).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapItemKind {
    /// A curve (silx `items.Curve`).
    Curve,
    /// A histogram (silx `items.Histogram`) — snapped under [`SnappingMode::CURVE`].
    Histogram,
    /// A scatter (silx `items.Scatter`) — snapped under [`SnappingMode::SCATTER`].
    Scatter,
    /// Any other item, never a snap candidate.
    Other,
}

/// One plot item described for snapping candidate selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapItem {
    /// The item's kind (silx `isinstance` test).
    pub kind: SnapItemKind,
    /// Whether the item is visible (silx `item.isVisible()`).
    pub visible: bool,
    /// Whether the item shows a symbol (silx `isinstance(item, SymbolMixIn) and
    /// item.getSymbol()` truthy).
    pub has_symbol: bool,
    /// Whether the item is the active curve/scatter (silx `getActiveCurve()` /
    /// `getActiveScatter()`).
    pub active: bool,
}

/// Select the snap-candidate items for `mode`, porting silx
/// `PositionInfo._updateStatusBar`'s item selection (PositionInfo.py:196-244).
///
/// Returns the indices into `items` that should be projected to pixels and fed
/// to [`snap_to_nearest`]. Empty when neither [`SnappingMode::CURVE`] nor
/// [`SnappingMode::SCATTER`] is set (silx engages snapping only then, :197).
///
/// Faithful asymmetry: in the all-items path silx's `CURVE` kind list is
/// `(Curve, Histogram)` (:217-219); the [`SnappingMode::ACTIVE_ONLY`] path
/// instead takes `getActiveCurve()` (a `Curve`, never a histogram) and
/// `getActiveScatter()` (:202-213), in that order. Both paths need a visible item: the
/// all-items path filters on `isVisible()` (:225) and the active path reaches
/// `Item.pick`, which returns `None` for a hidden item (items/core.py:526).
/// [`SnappingMode::SYMBOLS_ONLY`] then drops items without a symbol on either
/// path (:240-244).
///
/// The [`SnappingMode::CROSSHAIR`] gate (:198) is a live-cursor precondition the
/// caller applies; it does not affect which kinds are candidates.
#[must_use]
pub fn snapping_candidates(mode: SnappingMode, items: &[SnapItem]) -> Vec<usize> {
    let want_curve = mode.contains(SnappingMode::CURVE);
    let want_scatter = mode.contains(SnappingMode::SCATTER);
    if !want_curve && !want_scatter {
        return Vec::new();
    }
    let active_only = mode.contains(SnappingMode::ACTIVE_ONLY);
    let symbols_only = mode.contains(SnappingMode::SYMBOLS_ONLY);

    let mut selected: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            let kind_match = match item.kind {
                // The active-only path uses getActiveCurve (a Curve), so a
                // histogram is a CURVE candidate only in the all-items path.
                SnapItemKind::Curve => want_curve,
                SnapItemKind::Histogram => want_curve && !active_only,
                SnapItemKind::Scatter => want_scatter,
                SnapItemKind::Other => false,
            };
            if !kind_match {
                return false;
            }
            if !item.visible || (active_only && !item.active) {
                return false;
            }
            if symbols_only && !item.has_symbol {
                return false;
            }
            true
        })
        .map(|(i, _)| i)
        .collect();
    if active_only {
        // silx lists the active curve before the active scatter (:202-213).
        selected.sort_by_key(|&i| items[i].kind == SnapItemKind::Scatter);
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    /// silx `_PositionInfoLabel` is an `ElidedLabel`: a narrow row shortens
    /// the values that do not fit and keeps the full text in their tooltip.
    #[test]
    fn a_narrow_row_elides_the_values() {
        let shown = |width: f32| {
            let info = PositionInfo::with_xy();
            let used = std::rc::Rc::new(std::cell::Cell::new(0.0));
            let u = used.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(width, 40.0))
                .build_ui(move |ui| {
                    let r = ui.scope(|ui| info.ui(ui, Some([2.0, -1.234567e-8])));
                    u.set(r.response.rect.width());
                });
            h.run();
            let elided: Vec<String> = h
                .output()
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) if t.galley.elided => Some(t.galley.job.text.clone()),
                    _ => None,
                })
                .collect();
            (used.get(), elided)
        };
        assert_eq!(shown(600.0).1, Vec::<String>::new());
        let (used, elided) = shown(160.0);
        assert!(used <= 144.0, "row width {used}");
        assert_eq!(elided, ["-1.234567e-08"]);
    }

    /// silx names are plain `QLabel`s; only the values are
    /// `TextSelectableByMouse` (`_PositionInfoLabel`).
    #[test]
    fn only_the_values_are_selectable() {
        let info = PositionInfo::with_xy();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 40.0))
            .build_ui(move |ui| {
                info.ui(ui, Some([2.0, 3.0]));
            });
        h.run();
        let mut cursor_over = |wanted: &str| {
            let at = h
                .output()
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) if t.galley.job.text.starts_with(wanted) => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect(wanted);
            h.hover_at(at);
            h.run();
            h.output().platform_output.cursor_icon
        };
        assert_eq!(cursor_over("X:"), egui::CursorIcon::Default);
        assert_eq!(cursor_over("3"), egui::CursorIcon::Text);
    }

    /// `qGeomCalc` below the size hints (qlayoutengine.cpp:160-185): equal
    /// shares of the overdraft, no box under its minimum.
    #[test]
    fn boxes_share_the_overdraft_down_to_their_minimum() {
        assert_eq!(shrink_boxes(&[100.0, 100.0], 10.0, 300.0), [100.0, 100.0]);
        assert_eq!(shrink_boxes(&[100.0, 80.0], 10.0, 139.0), [79.0, 60.0]);
        assert_eq!(shrink_boxes(&[100.0, 20.0], 10.0, 60.0), [50.0, 10.0]);
        assert_eq!(shrink_boxes(&[100.0, 80.0], 10.0, 5.0), [10.0, 10.0]);
    }

    #[test]
    fn default_is_xy() {
        let p = PositionInfo::default();
        assert_eq!(p.len(), 2);
        let v = p.values(Some([3.0, 4.0]));
        assert_eq!(v, vec!["3".to_owned(), "4".to_owned()]);
    }

    #[test]
    fn no_cursor_shows_placeholder() {
        let p = PositionInfo::default();
        let v = p.values(None);
        assert_eq!(v, vec!["------".to_owned(), "------".to_owned()]);
    }

    #[test]
    fn polar_radius_is_hypot() {
        let p = PositionInfo::polar();
        // (3,4) -> radius 5, angle atan2(4,3) deg ~= 53.13010...
        let v = p.values(Some([3.0, 4.0]));
        assert_eq!(v[0], "5");
        // %.7g of 53.13010235... -> "53.1301" (trailing zero trimmed by %g).
        assert_eq!(v[1], "53.1301");
    }

    #[test]
    fn polar_angle_on_axes() {
        let p = PositionInfo::polar();
        // (1, 0) -> radius 1, angle 0.
        let v = p.values(Some([1.0, 0.0]));
        assert_eq!(v[0], "1");
        assert_eq!(v[1], "0");
        // (0, 1) -> angle 90.
        let v = p.values(Some([0.0, 1.0]));
        assert_eq!(v[1], "90");
    }

    #[test]
    fn value_follows_the_value_to_string_branches() {
        // PositionInfo.py:306-318: str as-is, Real "%.7g", tuple/list joined
        // with ", " (recursively), anything else str().
        assert_eq!(Value::from("1/3").to_text(), "1/3");
        assert_eq!(Value::from(1.0 / 3.0).to_text(), "0.3333333");
        assert_eq!(Value::from(12345678_i32).to_text(), "1.234568e+07");
        assert_eq!(Value::from(true).to_text(), "1");
        assert_eq!(Value::from([1.5, 2.0]).to_text(), "1.5, 2");
        let nested = Value::List(vec![Value::from("a"), Value::from(vec![0.5, 1e-5])]);
        assert_eq!(nested.to_text(), "a, 0.5, 1e-05");
        assert_eq!(Value::List(vec![]).to_text(), "");
    }

    #[test]
    fn a_converter_may_return_a_sequence() {
        let mut p = PositionInfo::new(vec![]);
        p.push("Pair", Box::new(|x, y| [x, y].into()));
        assert_eq!(p.values(Some([1.0, 2.5])), ["1, 2.5"]);
    }

    #[test]
    fn custom_numeric_converter() {
        let mut p = PositionInfo::new(vec![]);
        p.push("Sum", Box::new(|x, y| (x + y).into()));
        assert!(!p.is_empty());
        let v = p.values(Some([2.5, 1.5]));
        assert_eq!(v, vec!["4".to_owned()]);
    }

    #[test]
    fn custom_string_converter() {
        let p = PositionInfo::new(vec![(
            "Quad".to_owned(),
            Box::new(|x: f64, y: f64| {
                if x >= 0.0 && y >= 0.0 {
                    "I".into()
                } else {
                    "other".into()
                }
            }),
        )]);
        assert_eq!(p.values(Some([1.0, 1.0])), vec!["I".to_owned()]);
        assert_eq!(p.values(Some([-1.0, 1.0])), vec!["other".to_owned()]);
    }

    #[test]
    fn format_value_seven_sig_figs() {
        // %.7g of 1/3.
        assert_eq!(format_value(1.0 / 3.0), "0.3333333");
        assert_eq!(format_value(1234567.0), "1234567");
        // 8 sig figs collapses to exponential under %g (exp >= 7).
        assert_eq!(format_value(12345678.0), "1.234568e+07");
    }

    #[test]
    fn format_value_non_finite() {
        assert_eq!(format_value(f64::NAN), "nan");
        assert_eq!(format_value(f64::INFINITY), "inf");
        assert_eq!(format_value(f64::NEG_INFINITY), "-inf");
    }

    #[test]
    fn format_value_keeps_the_sign_of_negative_zero() {
        // Python: '%.7g' % -0.0 == '-0'
        assert_eq!(format_value(-0.0), "-0");
        assert_eq!(format_value(0.0), "0");
    }

    #[test]
    fn snap_picks_nearest_within_radius() {
        // Two candidates; cursor closest to the second. Both within 5px.
        let cursor = [10.0, 10.0];
        let candidates = [
            ([13.0, 10.0], [1.0, 2.0]), // 3px away
            ([10.0, 12.0], [3.0, 4.0]), // 2px away (closest)
        ];
        let snap = snap_to_nearest(cursor, &[&candidates[..]], SNAP_THRESHOLD_DIST).unwrap();
        assert_eq!(snap.index, 1);
        assert_eq!(snap.data, [3.0, 4.0]);
    }

    #[test]
    fn snap_returns_none_when_all_outside_radius() {
        // Nearest is 6px away, threshold 5px -> no snap (silx red label state).
        let cursor = [0.0, 0.0];
        let candidates = [([6.0, 0.0], [1.0, 1.0])];
        assert_eq!(
            snap_to_nearest(cursor, &[&candidates[..]], SNAP_THRESHOLD_DIST),
            None
        );
    }

    #[test]
    fn snap_includes_point_exactly_on_radius() {
        // silx uses `<=` (closestSqDistInPixels <= sqDistInPixels): a point at
        // exactly the threshold distance snaps.
        let cursor = [0.0, 0.0];
        let candidates = [([5.0, 0.0], [7.0, 8.0])];
        let snap = snap_to_nearest(cursor, &[&candidates[..]], SNAP_THRESHOLD_DIST).unwrap();
        assert_eq!(snap.data, [7.0, 8.0]);
    }

    #[test]
    fn snap_skips_non_finite_candidates() {
        // A NaN pixel position is skipped (silx isfinite guard); the finite
        // in-range point still wins.
        let cursor = [0.0, 0.0];
        let candidates = [([f64::NAN, 0.0], [9.0, 9.0]), ([2.0, 0.0], [1.0, 1.0])];
        let snap = snap_to_nearest(cursor, &[&candidates[..]], SNAP_THRESHOLD_DIST).unwrap();
        assert_eq!(snap.index, 1);
        assert_eq!(snap.data, [1.0, 1.0]);
    }

    #[test]
    fn snap_empty_candidates_is_none() {
        assert_eq!(
            snap_to_nearest([0.0, 0.0], &[&[]], SNAP_THRESHOLD_DIST),
            None
        );
    }

    #[test]
    fn snap_tie_resolves_to_later_item_but_first_within_an_item() {
        let cursor = [0.0, 0.0];
        let a = [([3.0, 0.0], [1.0, 1.0])];
        let b = [([0.0, 3.0], [2.0, 2.0]), ([3.0, 0.0], [3.0, 3.0])];
        // Equal distance in two items: silx `<=` keeps the later item's point.
        let snap = snap_to_nearest(cursor, &[&a[..], &b[..]], SNAP_THRESHOLD_DIST).unwrap();
        assert_eq!((snap.index, snap.data), (1, [2.0, 2.0]));
        // Equal distance inside one item: `nanargmin` keeps the first.
        let snap = snap_to_nearest(cursor, &[&b[..]], SNAP_THRESHOLD_DIST).unwrap();
        assert_eq!((snap.index, snap.data), (0, [2.0, 2.0]));
    }

    fn item(kind: SnapItemKind, visible: bool, has_symbol: bool, active: bool) -> SnapItem {
        SnapItem {
            kind,
            visible,
            has_symbol,
            active,
        }
    }

    #[test]
    fn snapping_disabled_without_a_kind_flag() {
        // No CURVE / SCATTER bit -> silx never engages snapping (:197), even
        // with the modifier bits set.
        let items = [item(SnapItemKind::Curve, true, true, true)];
        assert!(snapping_candidates(SnappingMode::DISABLED, &items).is_empty());
        assert!(
            snapping_candidates(
                SnappingMode::ACTIVE_ONLY | SnappingMode::SYMBOLS_ONLY,
                &items
            )
            .is_empty()
        );
    }

    #[test]
    fn snapping_curve_all_items_takes_visible_curves_and_histograms() {
        // CURVE all-items path: visible Curve + Histogram, skipping Scatter,
        // invisible items, and Other (silx kinds = (Curve, Histogram), :217-225).
        let items = [
            item(SnapItemKind::Curve, true, false, false),
            item(SnapItemKind::Histogram, true, false, false),
            item(SnapItemKind::Curve, false, false, false), // invisible
            item(SnapItemKind::Scatter, true, false, false), // wrong kind
            item(SnapItemKind::Other, true, false, false),
        ];
        assert_eq!(snapping_candidates(SnappingMode::CURVE, &items), vec![0, 1]);
    }

    #[test]
    fn snapping_scatter_all_items_takes_visible_scatters_only() {
        let items = [
            item(SnapItemKind::Scatter, true, false, false),
            item(SnapItemKind::Curve, true, false, false),
            item(SnapItemKind::Scatter, false, false, false), // invisible
        ];
        assert_eq!(snapping_candidates(SnappingMode::SCATTER, &items), vec![0]);
        // CURVE|SCATTER takes both kinds.
        assert_eq!(
            snapping_candidates(SnappingMode::CURVE | SnappingMode::SCATTER, &items),
            vec![0, 1]
        );
    }

    #[test]
    fn snapping_active_only_needs_visibility_and_excludes_histograms() {
        // Active-only uses getActiveCurve/getActiveScatter, but a hidden item
        // never picks (items/core.py:526) and a histogram is NOT an "active
        // curve".
        let items = [
            item(SnapItemKind::Curve, false, false, true), // active, invisible -> dropped
            item(SnapItemKind::Curve, true, false, false), // not active -> skipped
            item(SnapItemKind::Histogram, true, false, true), // active histogram -> excluded
            item(SnapItemKind::Scatter, true, false, true), // active scatter -> kept
        ];
        assert_eq!(
            snapping_candidates(
                SnappingMode::CURVE | SnappingMode::SCATTER | SnappingMode::ACTIVE_ONLY,
                &items
            ),
            vec![3]
        );
    }

    #[test]
    fn snapping_active_only_lists_the_curve_before_the_scatter() {
        // silx builds [activeCurve, activeScatter] (:202-213), whatever the
        // item order; the later item wins an equal-distance tie.
        let items = [
            item(SnapItemKind::Scatter, true, false, true),
            item(SnapItemKind::Curve, true, false, true),
        ];
        assert_eq!(
            snapping_candidates(
                SnappingMode::CURVE | SnappingMode::SCATTER | SnappingMode::ACTIVE_ONLY,
                &items
            ),
            vec![1, 0]
        );
    }

    #[test]
    fn snapping_symbols_only_drops_items_without_a_symbol() {
        // SYMBOLS_ONLY filters on both paths (silx :240-244).
        let items = [
            item(SnapItemKind::Curve, true, true, false), // has symbol -> kept
            item(SnapItemKind::Curve, true, false, false), // no symbol -> dropped
        ];
        assert_eq!(
            snapping_candidates(SnappingMode::CURVE | SnappingMode::SYMBOLS_ONLY, &items),
            vec![0]
        );
    }

    #[test]
    fn snapping_mode_bits_and_contains() {
        let mode = SnappingMode::CURVE | SnappingMode::ACTIVE_ONLY;
        assert!(mode.contains(SnappingMode::CURVE));
        assert!(mode.contains(SnappingMode::ACTIVE_ONLY));
        assert!(!mode.contains(SnappingMode::SCATTER));
        // silx flag values: CURVE=1<<3, ACTIVE_ONLY=1<<1.
        assert_eq!(mode.bits(), (1 << 3) | (1 << 1));
    }

    // --- pick_filled_histogram (Histogram.__pickFilledHistogram port) ---

    #[test]
    fn filled_histogram_picks_anywhere_inside_the_bar() {
        // Cursor in the MIDDLE of the tall bar [4,6)×[0,9] — far from the
        // apex — still picks bin 2 (histogram.py:262-291).
        let edges = [0.0, 2.0, 4.0, 6.0, 8.0];
        let counts = [1.0, 3.0, 9.0, 2.0];
        assert_eq!(
            pick_filled_histogram(&edges, &counts, 0.0, 5.0, 4.5),
            Some(2)
        );
        // Above the bar's value: outside the [baseline, value] band.
        assert_eq!(pick_filled_histogram(&edges, &counts, 0.0, 7.0, 4.5), None);
    }

    #[test]
    fn filled_histogram_bounds_are_strict_and_include_zero() {
        let edges = [0.0, 2.0, 4.0];
        let counts = [3.0, 5.0];
        // Exactly on the y bounds max (5.0) or the x edges: strict `<` gates
        // (histogram.py:258-260).
        assert_eq!(pick_filled_histogram(&edges, &counts, 0.0, 1.0, 5.0), None);
        assert_eq!(pick_filled_histogram(&edges, &counts, 0.0, 0.0, 1.0), None);
        assert_eq!(pick_filled_histogram(&edges, &counts, 0.0, 4.0, 1.0), None);
    }

    #[test]
    fn filled_histogram_interior_edge_belongs_to_the_left_bin() {
        // searchsorted(side="left") - 1: x exactly on an interior edge maps to
        // the bin LEFT of it (histogram.py:263-267).
        let edges = [0.0, 2.0, 4.0];
        let counts = [3.0, 5.0];
        assert_eq!(
            pick_filled_histogram(&edges, &counts, 0.0, 2.0, 1.0),
            Some(0)
        );
    }

    #[test]
    fn filled_histogram_downward_bar_picks_below_the_baseline() {
        // value < baseline: the band is [value, baseline] (histogram.py:275-281),
        // and the silx bounds include 0 via min(0, nanmin(values)).
        let edges = [0.0, 2.0, 4.0];
        let counts = [-4.0, 3.0];
        assert_eq!(
            pick_filled_histogram(&edges, &counts, 0.0, 1.0, -2.0),
            Some(0)
        );
        assert_eq!(pick_filled_histogram(&edges, &counts, 0.0, 1.0, 1.0), None);
    }
}

#[cfg(test)]
mod converter_error_tests {
    use super::*;

    #[test]
    fn a_failing_converter_shows_error_and_leaves_the_others() {
        let mut bar = PositionInfo::with_xy();
        bar.push_fallible(
            "Bad",
            Box::new(|x, _| {
                if x > 0.0 {
                    Err("boom".into())
                } else {
                    Ok("fine".into())
                }
            }),
        );
        assert_eq!(bar.values(Some([1.0, 2.0])), ["1", "2", "Error"]);
        assert_eq!(bar.values(Some([-1.0, 2.0])), ["-1", "2", "fine"]);
    }

    #[test]
    fn a_panicking_converter_shows_error() {
        let mut bar = PositionInfo::with_xy();
        bar.push("Boom", Box::new(|_, _| panic!("converter bug")));
        assert_eq!(bar.values(Some([1.0, 2.0])), ["1", "2", "Error"]);
        assert_eq!(bar.values(None), ["------", "------", "------"]);
    }

    /// Shapes of the second pass: the plot fonts register after the first.
    fn bar_shapes(extra: &[(&str, String)]) -> Vec<egui::epaint::ClippedShape> {
        use crate::test_util::HeadlessRun;
        let bar = PositionInfo::with_xy();
        let ctx = egui::Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let mut out = None;
        for _ in 0..2 {
            out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                bar.ui_with_extra(ui, None, true, extra);
            }));
        }
        out.unwrap().shapes
    }

    fn label_format(shapes: &[egui::epaint::ClippedShape], text: &str) -> egui::TextFormat {
        shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.galley.job.sections[0].format.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {text:?} text"))
    }

    #[test]
    fn field_names_are_bold() {
        // PositionInfo.py:128: `QLabel("<b>" + name + ":</b>")`.
        let shapes = bar_shapes(&[("Data", "1".into())]);
        for name in ["X:", "Y:", "Data:"] {
            let f = label_format(&shapes, name);
            assert_eq!(f.font_id.family, crate::widget::plot_font::bold_family());
        }
        let value = label_format(&shapes, "------");
        assert_ne!(
            value.font_id.family,
            crate::widget::plot_font::bold_family()
        );
    }

    #[test]
    fn a_bar_with_no_plot_takes_the_host_theme() {
        use crate::test_util::HeadlessRun;
        let bar = PositionInfo::with_xy();
        let ctx = egui::Context::default();
        let name_colour = |visuals: egui::Visuals| {
            ctx.set_visuals(visuals);
            let mut out = None;
            for _ in 0..2 {
                out = Some(ctx.run_headless(egui::RawInput::default(), |ui| {
                    bar.ui_with_extra(ui, None, true, &[]);
                }));
            }
            label_format(&out.unwrap().shapes, "X:").color
        };
        assert_eq!(name_colour(egui::Visuals::light()), egui::Color32::BLACK);
        assert_eq!(
            name_colour(egui::Visuals::dark()),
            crate::widget::palette::fusion_dark_visuals().text_color()
        );
    }

    #[test]
    fn field_names_are_black() {
        // silx QLabel text is the palette's WindowText, not egui's grey.
        let shapes = bar_shapes(&[]);
        for name in ["X:", "Y:"] {
            assert_eq!(label_format(&shapes, name).color, egui::Color32::BLACK);
        }
    }

    #[test]
    fn the_row_is_one_label_high() {
        // silx lays the labels out with zero margins: the strip is one
        // `QFontMetrics.height()` `QLabel` tall (17 px in w5/plot2d_image.silx.png).
        use crate::test_util::HeadlessRun;
        let bar = PositionInfo::with_xy();
        let ctx = egui::Context::default();
        let mut height = 0.0;
        let mut font_height = 0.0;
        for _ in 0..2 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
                let top = ui.cursor().min.y;
                bar.ui_with_extra(ui, None, true, &[("Data", "1".into())]);
                height = ui.min_rect().max.y - top;
            });
        }
        assert_eq!(height, font_height);
    }

    #[test]
    fn value_fields_are_at_least_fourteen_hashes_wide() {
        // `_PositionInfoLabel.sizeHint`: the "------" field is padded to the
        // width of "##############", so the next name starts that far on.
        use crate::test_util::HeadlessRun;
        let bar = PositionInfo::with_xy();
        let ctx = egui::Context::default();
        let mut hashes = 0.0;
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            hashes = ui
                .painter()
                .layout_no_wrap("#".repeat(14), font, egui::Color32::BLACK)
                .size()
                .x;
            bar.ui(ui, None);
        });
        let x_of = |text: &str| {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos.x),
                    _ => None,
                })
                .unwrap()
        };
        let step = x_of("Y:") - x_of("X:");
        assert!(step >= hashes + 2.0 * LAYOUT_SPACING, "{step} vs {hashes}");
    }
}
