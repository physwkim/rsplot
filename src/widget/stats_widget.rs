//! Statistics table widget ported from silx `gui/plot/StatsWidget.py`.
//!
//! [`StatsWidget`] renders one row per tracked item and one column per
//! statistic (min / coords min / max / coords max / COM / mean / std),
//! mirroring silx `DEFAULT_STATS` (StatsWidget.py:1266-1276) exactly. The
//! sum/delta aggregates of [`crate::core::stats::Stats`] stay available on the
//! computed [`Stats`] rows but are not default table columns (silx's default
//! table has none).
//!
//! It has an auto/manual update mode (silx `setUpdateMode`,
//! StatsWidget.py:1258-1263, API only) and a "use visible data range" toggle (silx
//! `setStatsOnVisibleData`, StatsWidget.py:1254) that selects between
//! [`StatScope::All`] and [`StatScope::OnLimits`].
//!
//! Numeric formatting uses [`format_stat`], a pure port of silx
//! `StatFormatter.format` (statshandler.py:77-84: `"{0:.3f}"`, `"--"` for
//! `None`). A pure significant-digits helper [`format_significant`] is also
//! provided for callers that prefer significant-figure rounding.

use std::collections::HashMap;
use std::sync::Arc;

use crate::core::stats::{ComCoord, StatScope, Stats};
use crate::widget::fit_widget::{
    HEADER_HEIGHT, ROW_HEADER_MARGIN, ROW_HEIGHT, item_table_cell, item_table_header,
};
use crate::widget::form::{LineEditSpec, body_line_edit_height};
use crate::widget::icons;
use crate::widget::icons::{
    ButtonText, icon_button_sized, icon_push_button, qt_label, read_only_line_edit,
    toolbar_line_separator,
};
use crate::widget::item_view::{self, CurrentIndex};
use crate::widget::qt_font_metrics;

/// One tracked input row for the table.
///
/// Curve rows carry `(xs, ys)`; histogram rows carry the `N` raw counts at
/// their bin-anchor x positions; scatter rows carry `(xs, ys, values)`; image
/// rows carry scalar pixel data plus the origin/scale geometry needed to map
/// COM and argmin/argmax indices back to data coordinates (silx maps through
/// the axes, stats.py:819-838).
pub enum StatsInput<'a> {
    /// A curve `(xs, ys)`.
    Curve {
        /// X data.
        xs: &'a [f64],
        /// Y data.
        ys: &'a [f64],
    },
    /// A histogram: `N` raw counts at their `N` bin-anchor x positions (silx
    /// `_HistogramContext`, stats.py:376-414 — `values = yData`, `axes =
    /// (xData,)` with `xData = item._revertComputeEdges(edges, alignment)`),
    /// **not** the rendered 2N step polyline.
    Histogram {
        /// Bin-anchor x positions (`_revertComputeEdges` output, length `N`).
        xs: &'a [f64],
        /// Raw bin counts (length `N`).
        counts: &'a [f64],
    },
    /// A scatter: statistics over the per-point `values` array with `(x, y)`
    /// position axes (silx `_ScatterContext`, stats.py:425-498).
    Scatter {
        /// X positions.
        xs: &'a [f64],
        /// Y positions.
        ys: &'a [f64],
        /// Per-point values (the statistic data).
        values: &'a [f64],
    },
    /// A 2D scalar image in row-major order (`data[row * width + col]`).
    Image {
        /// Row-major scalar pixel data.
        data: &'a [f64],
        /// Image width in pixels.
        width: usize,
        /// Image height in pixels.
        height: usize,
        /// Data-space top-left corner `(x, y)`.
        origin: (f64, f64),
        /// Data-space pixel size `(dx, dy)`.
        scale: (f64, f64),
    },
}

impl StatsInput<'_> {
    /// The `Kind` column text (silx `_getKind` item class names, lower case).
    pub fn kind(&self) -> &'static str {
        match self {
            StatsInput::Curve { .. } => "curve",
            StatsInput::Histogram { .. } => "histogram",
            StatsInput::Scatter { .. } => "scatter",
            StatsInput::Image { .. } => "image",
        }
    }

    /// Compute the stats for this input under the given scope. An x-range ROI
    /// applies only under [`StatScope::All`] (silx tests `onlimits` before
    /// `roi`) and only to curve, histogram and scatter inputs; an image ROI is
    /// 2D and not expressible as an x-range.
    fn compute(&self, scope: StatScope, roi: Option<(f64, f64)>) -> Stats {
        let roi = roi.filter(|_| scope == StatScope::All);
        match (self, roi) {
            (StatsInput::Curve { xs, ys }, Some((from, to))) => {
                return Stats::for_curve_roi(xs, ys, from, to);
            }
            (StatsInput::Histogram { xs, counts }, Some((from, to))) => {
                return Stats::for_curve_roi(xs, counts, from, to);
            }
            (StatsInput::Scatter { xs, ys, values }, Some((from, to))) => {
                return Stats::for_scatter_roi(xs, ys, values, from, to);
            }
            _ => {}
        }
        match self {
            StatsInput::Curve { xs, ys } => Stats::for_curve(xs, ys, scope),
            // silx _HistogramContext reduces exactly like the curve context:
            // values = the N counts, position axis = the N bin anchors, with
            // the same x-only on-limits mask (stats.py:387-414).
            StatsInput::Histogram { xs, counts } => Stats::for_curve(xs, counts, scope),
            StatsInput::Scatter { xs, ys, values } => Stats::for_scatter(xs, ys, values, scope),
            StatsInput::Image {
                data,
                width,
                height,
                origin,
                scale,
            } => Stats::for_image(data, *width, *height, *origin, *scale, scope),
        }
    }
}

/// How the table refreshes its computed values.
///
/// Mirrors silx `UpdateMode` (StatsWidget.py:1258-1263): in [`Auto`] mode the
/// stats recompute every frame from the current inputs; in [`Manual`] mode
/// they only recompute when the user presses the update button (or
/// [`StatsWidget::request_update`] is called).
///
/// [`Auto`]: UpdateMode::Auto
/// [`Manual`]: UpdateMode::Manual
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UpdateMode {
    /// Recompute every frame (silx auto update).
    #[default]
    Auto,
    /// Recompute only on explicit request (silx manual update).
    Manual,
}

/// The work a [`StatsWidget`] owes its next recompute, the larger covering the
/// smaller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Pending {
    Idle,
    /// New values for the items of the table (silx `_updateAllStats`).
    Values,
    /// The table anew from the visible items (silx `_updateItemObserve`).
    #[default]
    Table,
}

type CustomCompute = dyn Fn(&StatsInput<'_>, StatScope) -> Option<f64> + Send + Sync;

/// A user-defined statistic column (silx `Stat` / `StatBase` passed to
/// `StatsHandler`): `compute` gets the item's data and the scope and returns
/// the value, `None` rendering as `--`.
#[derive(Clone)]
pub struct CustomStat {
    name: String,
    description: Option<String>,
    /// `StatFormatter("{0:.<n>f}")` decimals; `None` is silx's no-formatter
    /// `str(val)`.
    decimals: Option<usize>,
    /// Compatible item kinds (silx `StatBase.compatibleKinds`).
    kinds: Vec<&'static str>,
    compute: Arc<CustomCompute>,
}

impl CustomStat {
    /// A statistic named `name` (the column header) computed by `compute`.
    pub fn new(
        name: impl Into<String>,
        compute: impl Fn(&StatsInput<'_>, StatScope) -> Option<f64> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            description: None,
            decimals: None,
            kinds: vec!["curve", "image", "scatter", "histogram"],
            compute: Arc::new(compute),
        }
    }

    /// Header tooltip (silx `Stat.description`).
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Restrict the statistic to these item kinds (`"curve"`, `"image"`,
    /// `"scatter"`, `"histogram"`); other kinds show an undefined value. The
    /// default is all four (silx `BASIC_COMPATIBLE_KINDS`).
    pub fn with_kinds(mut self, kinds: &[&'static str]) -> Self {
        self.kinds = kinds.to_vec();
        self
    }

    /// Format with silx `StatFormatter("{0:.<decimals>f}")`: fixed decimals
    /// and `--` for `None`. Without it the value prints as Python `str(val)`
    /// (`None` for an undefined value).
    pub fn with_fixed_decimals(mut self, decimals: usize) -> Self {
        self.decimals = Some(decimals);
        self
    }

    fn format(&self, value: Option<f64>) -> String {
        match (self.decimals, value) {
            (Some(d), Some(v)) if !v.is_nan() => format!("{v:.d$}"),
            (Some(_), Some(_)) => "nan".to_owned(),
            (Some(_), None) => "--".to_owned(),
            (None, Some(v)) => python_repr_float(v),
            (None, None) => "None".to_owned(),
        }
    }

    /// The column header text.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Debug for CustomStat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomStat")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A scrollable statistics table over a set of named items.
///
/// The widget holds only display configuration (update mode, on-limits
/// toggle, last-computed rows); the data is borrowed at render time so the
/// caller owns item storage. This keeps the widget free of GPU/plot state and
/// makes the formatting and computation paths unit-testable.
#[derive(Clone, Debug, Default)]
pub struct StatsWidget {
    update_mode: UpdateMode,
    /// When true, restrict stats to the visible data range
    /// ([`StatScope::OnLimits`]); silx `setStatsOnVisibleData`.
    on_visible_data: bool,
    /// x-range ROI `(from, to)` for curve, histogram and scatter items (silx
    /// `roi` of the stats contexts); ignored while `on_visible_data` is set.
    x_range_roi: Option<(f64, f64)>,
    /// Sort column and direction (`true` ascending); `None` keeps item order.
    /// `None` until a header is clicked: silx `StatsTable.setStats` replaces the
    /// columns after `setSortingEnabled(True)`, leaving the indicator past them.
    sort: Option<(usize, bool)>,
    /// What manual mode owes the table at the next recompute.
    pending: Pending,
    /// The items of the table, each with whether its row is shown (silx
    /// `isRowHidden`, which only auto mode changes).
    table: HashMap<String, bool>,
    /// Last computed rows: `(label, stats)`.
    rows: Vec<(String, Stats)>,
    /// `Kind` column text per row, parallel to `rows`.
    kinds: Vec<&'static str>,
    /// Custom stat values per row (one entry per custom stat), parallel to `rows`.
    custom_values: Vec<Vec<Option<f64>>>,
    custom_stats: Vec<CustomStat>,
    /// Only the active items are listed (silx `setDisplayOnlyActiveItem`).
    display_only_active: bool,
    /// Legends of the active items, one per kind.
    active: Vec<String>,
    /// [`Self::set_active_items`] has been told the plot's active items once:
    /// the first telling is the plot as the widget finds it, not a change.
    active_known: bool,
    /// The row (by legend) the user clicked or [`Self::set_selected`] set.
    selected: Option<String>,
    /// The table's current cell (`QAbstractItemView::currentIndex`).
    current: CurrentIndex<String>,
    /// Mode set by [`Self::set_update_mode`] not yet read through
    /// [`Self::take_update_mode_change`] (silx `sigUpdateModeChanged`).
    update_mode_changed: Option<UpdateMode>,
    /// A click not yet read through [`Self::take_selection_change`].
    selection_changed: bool,
}

impl StatsWidget {
    /// Create an empty stats table in auto-update mode over the full data
    /// range.
    pub fn new() -> Self {
        Self {
            update_mode: UpdateMode::Auto,
            on_visible_data: false,
            x_range_roi: None,
            sort: None,
            pending: Pending::Table,
            table: HashMap::new(),
            rows: Vec::new(),
            kinds: Vec::new(),
            custom_values: Vec::new(),
            custom_stats: Vec::new(),
            display_only_active: false,
            active: Vec::new(),
            active_known: false,
            selected: None,
            current: CurrentIndex::default(),
            selection_changed: false,
            update_mode_changed: None,
        }
    }

    /// Append a custom statistic column (silx `StatsHandler` with extra
    /// `Stat`s); it is computed on the next [`Self::recompute`].
    pub fn add_custom_stat(&mut self, stat: CustomStat) {
        self.custom_stats.push(stat);
        self.pending = Pending::Table;
    }

    /// List only the active item (silx `setDisplayOnlyActiveItem`).
    pub fn set_display_only_active_item(&mut self, only_active: bool) {
        if only_active == self.display_only_active {
            return;
        }
        if only_active {
            self.selected = None;
            self.selection_changed = false;
        }
        self.display_only_active = only_active;
        self.pending = Pending::Table;
    }

    /// Whether only the active item is listed.
    pub fn display_only_active_item(&self) -> bool {
        self.display_only_active
    }

    /// Tell the table which items (by legend) are the plot's active ones: one
    /// per kind (silx `getSelectedItems`, StatsWidget.py:185-193).
    pub fn set_active_items(&mut self, legends: &[&str]) {
        if self.active_known && self.active == legends {
            return;
        }
        // `setPlot` fills the table without selecting; only a later
        // `sigCurrentChanged` moves the selection (StatsWidget.py:640-668).
        let first = !std::mem::replace(&mut self.active_known, true);
        // Only the active-only table follows the current item with its rows
        // (`_updateCurrentItem`); the all-items one moves its selection to it
        // (`_plotCurrentChanged`, StatsWidget.py:702-712).
        if self.display_only_active {
            self.pending = Pending::Table;
        } else if !first {
            let became = legends
                .iter()
                .rfind(|l| !self.active.iter().any(|old| old == **l));
            let left = self
                .active
                .iter()
                .any(|old| !legends.contains(&old.as_str()));
            if became.is_some() || left {
                self.set_selected(became.copied());
                self.selection_changed = false;
            }
        }
        self.active = legends.iter().map(|l| (*l).to_owned()).collect();
    }

    /// The legend of the selected row.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Select a row by legend, e.g. when the plot's active item changed
    /// (silx `_currentChanged`); does not count as a user change.
    pub fn set_selected(&mut self, legend: Option<&str>) {
        self.selected = legend.map(str::to_owned);
    }

    /// The legend the user clicked since the last call, for the plot to make
    /// active (silx `_currentItemChanged` -> `setActiveCurve` / `setActiveImage`).
    pub fn take_selection_change(&mut self) -> Option<String> {
        std::mem::take(&mut self.selection_changed)
            .then(|| self.selected.clone())
            .flatten()
    }

    /// Click a row (silx `currentItemChanged`).
    pub fn select_row(&mut self, legend: &str) {
        if self.display_only_active {
            return;
        }
        if self.selected.as_deref() != Some(legend) {
            self.selected = Some(legend.to_owned());
            self.selection_changed = true;
        }
    }

    /// The column headers: `Legend`, `Kind`, then every stat name through
    /// Python `str.capitalize` (silx `StatsTable.setStats`, StatsWidget.py:627).
    pub fn columns(&self) -> Vec<String> {
        ["Legend", "Kind"]
            .into_iter()
            .map(str::to_owned)
            .chain(
                STAT_COLUMNS
                    .into_iter()
                    .chain(self.custom_stats.iter().map(|s| s.name.as_str()))
                    .map(py_capitalize),
            )
            .collect()
    }

    /// Tooltip of column `col`'s header (silx `StatBase.description`).
    pub fn header_tooltip(&self, col: usize) -> Option<&str> {
        match col.checked_sub(2)? {
            n if n < STAT_COLUMNS.len() => (STAT_COLUMNS[n] == "COM").then_some("Center of mass"),
            n => self
                .custom_stats
                .get(n - STAT_COLUMNS.len())?
                .description
                .as_deref(),
        }
    }

    /// Tooltip of the body cells of column `col` (silx `StatBase.getToolTip`).
    pub fn cell_tooltip(&self, col: usize) -> Option<&'static str> {
        match *STAT_COLUMNS.get(col.checked_sub(2)?)? {
            "coords min" => Some("Coordinates of the first minimum value of the data"),
            "coords max" => Some("Coordinates of the first maximum value of the data"),
            "COM" => Some("Compute the center of mass of the dataset"),
            _ => None,
        }
    }

    /// The cell texts of row `i` in [`Self::columns`] order.
    pub fn row_texts(&self, i: usize) -> Vec<String> {
        let (label, stats) = &self.rows[i];
        let mut cells = vec![label.clone(), self.kinds[i].to_owned()];
        cells.extend(row_cells(stats));
        cells.extend(
            self.custom_stats
                .iter()
                .zip(&self.custom_values[i])
                .map(|(stat, v)| stat.format(*v)),
        );
        cells
    }

    /// Current update mode.
    pub fn update_mode(&self) -> UpdateMode {
        self.update_mode
    }

    /// Set the update mode (silx `setUpdateMode`).
    pub fn set_update_mode(&mut self, mode: UpdateMode) {
        if mode != self.update_mode {
            self.update_mode = mode;
            self.update_mode_changed = Some(mode);
        }
    }

    /// The new mode if [`Self::set_update_mode`] changed it since the last
    /// call (silx `sigUpdateModeChanged`).
    pub fn take_update_mode_change(&mut self) -> Option<UpdateMode> {
        self.update_mode_changed.take()
    }

    /// Whether statistics are restricted to the visible data range.
    pub fn on_visible_data(&self) -> bool {
        self.on_visible_data
    }

    /// Set whether to restrict statistics to the visible data range
    /// (silx `setStatsOnVisibleData`).
    pub fn set_on_visible_data(&mut self, value: bool) {
        self.on_visible_data = value;
    }

    /// Restrict curve, histogram and scatter statistics to `from <= x <= to`
    /// (silx stats `roi`); `None` clears it.
    pub fn set_x_range_roi(&mut self, roi: Option<(f64, f64)>) {
        self.x_range_roi = roi;
        self.request_update();
    }

    /// The x-range ROI, if set.
    pub fn x_range_roi(&self) -> Option<(f64, f64)> {
        self.x_range_roi
    }

    /// Sort the rows by column `col` (`(col, ascending)`), or restore item
    /// order with `None`. The order is kept across [`Self::recompute`], like
    /// Qt's sorting-enabled table. Formatted stat columns (Min, Max, Mean,
    /// Std and custom ones with decimals) compare by float value, others by
    /// text (silx `_FloatItem`).
    pub fn sort_by_column(&mut self, sort: Option<(usize, bool)>) {
        self.sort = sort;
        self.apply_sort();
    }

    fn apply_sort(&mut self) {
        let Some((col, ascending)) = self.sort else {
            return;
        };
        let texts: Vec<String> = (0..self.rows.len())
            .map(|i| self.row_texts(i).swap_remove(col))
            .collect();
        let numeric = col
            .checked_sub(2)
            .is_some_and(|n| match n.checked_sub(STAT_COLUMNS.len()) {
                None => ["min", "max", "mean", "std"].contains(&STAT_COLUMNS[n]),
                Some(k) => self
                    .custom_stats
                    .get(k)
                    .is_some_and(|s| s.decimals.is_some()),
            });
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by(|&a, &b| {
            let ord = cmp_cells(&texts[a], &texts[b], numeric);
            if ascending { ord } else { ord.reverse() }
        });
        self.rows = order.iter().map(|&i| self.rows[i].clone()).collect();
        self.kinds = order.iter().map(|&i| self.kinds[i]).collect();
        self.custom_values = order
            .iter()
            .map(|&i| self.custom_values[i].clone())
            .collect();
    }

    /// Request new values on the next [`Self::recompute`] / [`Self::ui`] call,
    /// regardless of update mode (silx manual update button). The table keeps
    /// its items and hidden rows.
    pub fn request_update(&mut self) {
        self.pending = self.pending.max(Pending::Values);
    }

    /// The last computed rows, as `(label, stats)`.
    pub fn rows(&self) -> &[(String, Stats)] {
        &self.rows
    }

    fn scope(&self, viewport: Viewport) -> StatScope {
        match (self.on_visible_data, viewport) {
            (true, Some((x_range, y_range))) => StatScope::OnLimits { x_range, y_range },
            _ => StatScope::All,
        }
    }

    /// Recompute the cached rows from the supplied inputs if needed.
    ///
    /// In [`UpdateMode::Auto`] this always recomputes and lists the visible
    /// items. In [`UpdateMode::Manual`] it recomputes only when an update was
    /// requested, and a row stays shown or hidden whatever its item's
    /// visibility becomes; the visible items are listed again only when the
    /// table is rebuilt (the item range or the stats change), and an added item
    /// is listed. `viewport` is the visible data rectangle
    /// `((x0, x1), (y0, y1))`, used only when on-visible-data is enabled.
    /// `hidden` names the inputs whose item is not visible.
    pub fn recompute(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        hidden: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        let auto = self.update_mode == UpdateMode::Auto;
        let pending = std::mem::replace(&mut self.pending, Pending::Idle);
        let compute_all = auto || pending != Pending::Idle;
        let follow_visibility = auto || pending == Pending::Table;
        let scope = self.scope(viewport);
        let listed: Vec<&(&str, StatsInput<'_>)> = inputs
            .iter()
            .filter(|(label, _)| {
                !self.display_only_active || self.active.iter().any(|a| a == label)
            })
            .collect();
        let old_rows = std::mem::take(&mut self.rows);
        let old_table = std::mem::take(&mut self.table);
        let old_kinds = std::mem::take(&mut self.kinds);
        let old_custom = std::mem::take(&mut self.custom_values);
        for (label, input) in listed {
            let shown = if follow_visibility {
                !hidden.contains(label)
            } else {
                old_table.get(*label).copied().unwrap_or(true)
            };
            self.table.insert((*label).to_owned(), shown);
            if !shown {
                continue;
            }
            let kept = (!compute_all)
                .then(|| old_rows.iter().position(|(l, _)| l == label))
                .flatten();
            if let Some(i) = kept {
                self.rows.push(old_rows[i].clone());
                self.kinds.push(old_kinds[i]);
                self.custom_values.push(old_custom[i].clone());
                continue;
            }
            self.rows
                .push(((*label).to_owned(), input.compute(scope, self.x_range_roi)));
            self.kinds.push(input.kind());
            self.custom_values.push(
                self.custom_stats
                    .iter()
                    .map(|s| {
                        s.kinds
                            .contains(&input.kind())
                            .then(|| (s.compute)(input, scope))
                            .flatten()
                    })
                    .collect(),
            );
        }
        self.apply_sort();
    }

    /// Render the toolbar (item and data-range choices, update mode) and the table.
    ///
    /// `inputs` is the current set of `(label, data)` items; `viewport` is the
    /// visible data rectangle used when the on-visible-data toggle is on.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        hidden: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        ui.scope(|ui| self.content(ui, inputs, hidden, viewport));
    }

    /// silx `_OptionsWidget` (StatsWidget.py:1069-1135): two exclusive pairs of
    /// 16px actions, the update action only in manual mode.
    fn options_toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(4).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                let button = |ui: &mut egui::Ui, icon, checked, name, tooltip| {
                    let text = ButtonText {
                        name,
                        tooltip: Some(tooltip),
                    };
                    icon_button_sized(ui, icon, 16.0, checked, true, text).clicked()
                };
                if button(
                    ui,
                    "stats-whole-items",
                    !self.display_only_active,
                    "All items",
                    "Display stats for all available items.",
                ) {
                    self.set_display_only_active_item(false);
                }
                if button(
                    ui,
                    "stats-active-items",
                    self.display_only_active,
                    "Active items only",
                    "Display stats for active items only.",
                ) {
                    self.set_display_only_active_item(true);
                }
                toolbar_line_separator(ui, 16.0);
                if button(
                    ui,
                    "stats-visible-data",
                    self.on_visible_data,
                    "Use the visible data range",
                    "Use the visible data range.\nIf activated the data is filtered to only \
                     use visible data of the plot. The filtering is a data sub-sampling. \
                     No interpolation is made to fit data to boundaries.",
                ) {
                    self.set_on_visible_data(true);
                }
                if button(
                    ui,
                    "stats-whole-data",
                    !self.on_visible_data,
                    "Use the full data range",
                    "Use the full data range.",
                ) {
                    self.set_on_visible_data(false);
                }
                if self.update_mode == UpdateMode::Manual {
                    toolbar_line_separator(ui, 16.0);
                    if button(
                        ui,
                        "view-refresh",
                        false,
                        "update statistics",
                        "update statistics",
                    ) {
                        self.request_update();
                    }
                }
            });
        });
    }

    fn content(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        hidden: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        crate::widget::palette::qwidget_defaults(ui);
        self.options_toolbar(ui);

        self.recompute(inputs, hidden, viewport);

        self.table(ui);
    }

    /// silx `StatsTable`.
    fn table(&mut self, ui: &mut egui::Ui) {
        let mut current = std::mem::take(&mut self.current);
        let columns = self.columns();
        let rows: Vec<Vec<String>> = (0..self.rows.len()).map(|i| self.row_texts(i)).collect();
        let keys: Vec<String> = self.rows.iter().map(|(legend, _)| legend.clone()).collect();
        // `QVBoxLayout`'s spacing under the tool bar.
        ui.add_space(LAYOUT_SPACING - ui.spacing().item_spacing.y);
        let header_tips: Vec<Option<&str>> =
            (0..columns.len()).map(|n| self.header_tooltip(n)).collect();
        let cell_tips: Vec<Option<&str>> =
            (0..columns.len()).map(|n| self.cell_tooltip(n)).collect();
        let click = ItemTable {
            id_salt: "stats_widget_grid",
            columns: &columns,
            header_tips: &header_tips,
            cell_tips: &cell_tips,
            rows: &rows,
            keys: &keys,
            selected: self
                .selected
                .as_deref()
                .and_then(|legend| self.rows.iter().position(|(l, _)| l == legend)),
            sort: self.sort,
            stretch_last: true,
            current: &mut current,
        }
        .show(ui);
        self.current = current;
        if let Some(n) = click.header {
            let ascending = !matches!(self.sort, Some((c, true)) if c == n);
            self.sort_by_column(Some((n, ascending)));
        }
        if let Some(i) = click.row {
            let legend = self.rows[i].0.clone();
            self.select_row(&legend);
        }
    }
}

/// A read-only sortable `QTableWidget` of silx's statistics widgets: numbered
/// rows, `ResizeToContents` columns, whole-row selection.
pub(crate) struct ItemTable<'a, K> {
    pub(crate) id_salt: &'a str,
    pub(crate) columns: &'a [String],
    /// Tooltips of the header sections and body cells, per column.
    pub(crate) header_tips: &'a [Option<&'a str>],
    pub(crate) cell_tips: &'a [Option<&'a str>],
    /// Cell texts in display order.
    pub(crate) rows: &'a [Vec<String>],
    /// The model identity of each of `rows`.
    pub(crate) keys: &'a [K],
    /// The highlighted display row.
    pub(crate) selected: Option<usize>,
    /// The sort indicator's column and whether it is ascending.
    pub(crate) sort: Option<(usize, bool)>,
    /// `QHeaderView::setStretchLastSection`.
    pub(crate) stretch_last: bool,
    /// The view's current index; the owner keeps it between frames.
    pub(crate) current: &'a mut CurrentIndex<K>,
}

/// The column header and display row an [`ItemTable`] saw clicked.
#[derive(Default)]
pub(crate) struct TableClick {
    pub(crate) header: Option<usize>,
    pub(crate) row: Option<usize>,
}

impl<K: Clone + PartialEq> ItemTable<'_, K> {
    /// Draws the table over the rest of `ui`.
    pub(crate) fn show(mut self, ui: &mut egui::Ui) -> TableClick {
        qt_font_metrics::whole_ppem(ui, |ui| {
            let size = ui.available_size().max(egui::vec2(0.0, TABLE_MIN_HEIGHT));
            let widths = self.column_widths(ui, size);
            let mut click = TableClick::default();
            let columns = self.columns.len();
            self.current.retain(self.keys, columns);
            let first = self.keys.first().filter(|_| columns > 0);
            let first = first.map(|key| (key.clone(), 0));
            self.current.update_focus(ui.input(|i| i.focused), first);
            icons::fusion_scroll_area(ui, self.id_salt, size, Some(&widths), |ui| {
                egui::Grid::new(self.id_salt)
                    .num_columns(widths.len())
                    .spacing(egui::Vec2::ZERO)
                    .min_col_width(0.0)
                    .show(ui, |ui| self.cells(ui, &widths, &mut click));
            });
            click
        })
    }

    fn cells(&mut self, ui: &mut egui::Ui, widths: &[f32], click: &mut TableClick) {
        let shown: Vec<usize> = (1..widths.len()).collect();
        item_table_header(ui, widths, &shown, |ui, col| {
            let n = col - 1;
            let indicator = self.sort.filter(|&(c, _)| c == n).map(|(_, up)| up);
            let response = header_section(ui, &self.columns[n], indicator);
            if response.clicked() {
                click.header = Some(n);
            }
            if let Some(tip) = self.header_tips[n] {
                icons::qt_tool_tip(response, tip);
            }
        });
        for (i, cells) in self.rows.iter().enumerate() {
            let number = (i + 1).to_string();
            item_table_cell(ui, widths, 0, ROW_HEIGHT, false, ROW_HEADER_MARGIN, |ui| {
                ui.label(number)
            });
            let selected = self.selected == Some(i);
            for (n, text) in cells.iter().enumerate() {
                let response = item_table_cell(ui, widths, n + 1, ROW_HEIGHT, false, 0.0, |ui| {
                    body_cell(ui, text, selected)
                });
                if response.clicked() {
                    click.row = Some(i);
                    self.current.set_current(self.keys[i].clone(), n);
                }
                if self.current.frames(&self.keys[i], n) {
                    item_view::paint_current_cell(ui.painter(), response.rect);
                }
                if let Some(tip) = self.cell_tips[n] {
                    response.on_hover_text(tip);
                }
            }
            ui.end_row();
        }
    }

    /// The row header's width, then the columns': `ResizeToContents`
    /// (StatsWidget.py:633-636, ROIStatsWidget.py:387).
    fn column_widths(&self, ui: &egui::Ui, size: egui::Vec2) -> Vec<f32> {
        let ctx = ui.ctx();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let bold = crate::widget::plot_font::bold_font_id(ctx, font.size);
        let advance = |text: &str| qt_font_metrics::horizontal_advance(ctx, &font, text);
        let numbers = advance(&self.rows.len().max(1).to_string());
        let mut widths = vec![numbers + 2.0 * ROW_HEADER_MARGIN];
        widths.extend(self.columns.iter().enumerate().map(|(n, title)| {
            let header = qt_font_metrics::horizontal_advance_f(ctx, &bold, title).ceil();
            self.rows
                .iter()
                .map(|cells| advance(&cells[n]) + CELL_PADDING)
                .fold(header + SECTION_PADDING, f32::max)
        }));
        if self.stretch_last
            && let Some((last, others)) = widths.split_last_mut()
        {
            let others: f32 = others.iter().sum();
            // The viewport inside the frame, less the vertical bar if one shows.
            let mut viewport = size.x - 2.0;
            let mut room = size.y - 2.0;
            if others + *last > viewport {
                room -= SCROLL_BAR;
            }
            if HEADER_HEIGHT + self.rows.len() as f32 * ROW_HEIGHT > room {
                viewport -= SCROLL_BAR;
            }
            // The last section takes what is left, or stays at its default size.
            let rest = viewport - others;
            *last = if rest >= *last {
                rest
            } else {
                DEFAULT_SECTION.max(*last)
            };
        }
        widths
    }
}

/// The widget layout's default spacing.
const LAYOUT_SPACING: f32 = 6.0;
/// The frame, header, one row and a scroll bar, kept where the host leaves less.
const TABLE_MIN_HEIGHT: f32 = HEADER_HEIGHT + ROW_HEIGHT + SCROLL_BAR + 2.0;
/// What a sorting-enabled `QHeaderView` section adds to its bold title's width
/// (margins and sort indicator); measured on silx's table.
const SECTION_PADDING: f32 = 27.0;
/// An item's text margins and grid line around its width.
const CELL_PADDING: f32 = 7.0;
/// `QHeaderView::defaultSectionSize`, which a stretched last section keeps
/// when the columns overflow.
const DEFAULT_SECTION: f32 = 100.0;
/// The width the sort indicator takes at a section's right.
const INDICATOR_WIDTH: f32 = 10.0;
/// Thickness of a Fusion scroll bar.
const SCROLL_BAR: f32 = 14.0;

/// A header section: its title centred (`Qt::AlignCenter`) in the room the
/// sort indicator leaves; `indicator` is `true` for an ascending sort.
fn header_section(ui: &mut egui::Ui, title: &str, indicator: Option<bool>) -> egui::Response {
    let cell = ui.max_rect();
    let response = ui.allocate_rect(cell, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, title));
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let mut span = cell.x_range();
    if let Some(ascending) = indicator {
        span.max -= INDICATOR_WIDTH;
        // Fusion points down for an ascending sort.
        let centre = egui::pos2(cell.right() - INDICATOR_WIDTH, cell.center().y);
        let dy = if ascending { 2.0 } else { -2.0 };
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                centre + egui::vec2(-4.0, -dy),
                centre + egui::vec2(4.0, -dy),
                centre + egui::vec2(0.0, dy),
            ],
            icons::scaled(ui.visuals().panel_fill, 74, 239),
            egui::Stroke::NONE,
        ));
    }
    let (x, galley) = icons::centred_line(ui.ctx(), span, title, &font, color);
    let line = qt_font_metrics::height(ui.ctx(), &font);
    let top = cell.top()
        + qt_font_metrics::drawn_text_offset(cell.height(), line)
        + qt_font_metrics::galley_shift(ui.ctx(), &font);
    let pos = egui::pos2(x, top);
    ui.painter().galley(pos, galley, color);
    response
}

/// A body cell: silx `StatsTable` aligns every item `AlignHCenter |
/// AlignVCenter` (StatsWidget.py:828); the selected row is highlighted whole.
fn body_cell(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    // `item_table_cell` hands the cell less its grid line.
    let cell = ui.max_rect();
    let response = ui.allocate_rect(cell, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, text));
    let visuals = ui.visuals();
    let mut color = visuals.text_color();
    if selected {
        ui.painter()
            .rect_filled(cell, 0.0, visuals.selection.bg_fill);
        color = visuals.selection.stroke.color;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (x, galley) = icons::centred_line(ui.ctx(), cell.x_range(), text, &font, color);
    let height = qt_font_metrics::height(ui.ctx(), &font);
    let top = cell.top()
        + qt_font_metrics::aligned_rect_offset(cell.height(), height)
        + qt_font_metrics::galley_shift(ui.ctx(), &font);
    ui.painter().galley(egui::pos2(x, top), galley, color);
    response
}

/// The label / read-only value pairs shared by [`BasicLineStatsWidget`] and
/// [`BasicGridStatsWidget`] (silx `_BaseLineStatsWidget`,
/// StatsWidget.py:1330-1488): the default stats of the active item of one
/// kind.
#[derive(Clone, Debug)]
struct LineStats {
    kind: &'static str,
    table: StatsWidget,
    /// One text per default stat; empty while no item is shown.
    values: Vec<String>,
    /// silx `showControl`: the update-mode control is shown.
    control_visible: bool,
    /// silx `showRadioButtons`: the auto / manual radio buttons are shown.
    radio_visible: bool,
    /// The data-range option changed: refresh at the next [`Self::observe`]
    /// even in manual mode (silx `setStatsOnVisibleData` -> `_updateAllStats`).
    refresh_pending: bool,
}

impl LineStats {
    fn new(kind: &'static str) -> Self {
        let mut table = StatsWidget::new();
        table.set_display_only_active_item(true);
        Self {
            kind,
            table,
            values: vec![String::new(); STAT_COLUMNS.len()],
            control_visible: true,
            radio_visible: false,
            refresh_pending: false,
        }
    }

    /// silx `setStatsOnVisibleData`: a change refreshes the values at once.
    fn set_on_visible_data(&mut self, on: bool) {
        if self.table.on_visible_data() != on {
            self.table.set_on_visible_data(on);
            self.refresh_pending = true;
        }
    }

    /// silx `UpdateModeWidget` (StatsWidget.py:986-1008): optional auto /
    /// manual radio buttons and the refresh button, which acts only in manual
    /// mode. Laid out from the right of a right-to-left `ui`.
    fn control_ui(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        vp: Viewport,
    ) {
        if !self.control_visible {
            return;
        }
        egui::Frame::NONE.inner_margin(9).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if icon_push_button(ui, "view-refresh", "update statistics").clicked()
                    && self.table.update_mode() == UpdateMode::Manual
                {
                    self.update_all(inputs, active, vp);
                }
                if self.radio_visible {
                    let mode = self.table.update_mode();
                    if ui.radio(mode == UpdateMode::Manual, "manual").clicked() {
                        self.table.set_update_mode(UpdateMode::Manual);
                    }
                    if ui.radio(mode == UpdateMode::Auto, "auto").clicked() {
                        self.table.set_update_mode(UpdateMode::Auto);
                    }
                }
            });
        });
    }

    /// `_updateAllStats`: fills the values from the single active item of the
    /// kind and leaves them untouched when there is none.
    fn update_all(&mut self, inputs: &[(&str, StatsInput<'_>)], active: &[&str], vp: Viewport) {
        if let Some(texts) = self.compute_active(inputs, active, vp) {
            self.values = texts;
        }
    }

    /// `_updateItemObserve`: like [`Self::update_all`] but blanks the values
    /// when no item of the kind is active; does nothing in manual mode.
    fn observe(&mut self, inputs: &[(&str, StatsInput<'_>)], active: &[&str], vp: Viewport) {
        if std::mem::take(&mut self.refresh_pending) {
            self.update_all(inputs, active, vp);
        }
        if self.table.update_mode() == UpdateMode::Manual {
            return;
        }
        self.values = self
            .compute_active(inputs, active, vp)
            .unwrap_or_else(|| vec![String::new(); STAT_COLUMNS.len()]);
    }

    fn compute_active(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        vp: Viewport,
    ) -> Option<Vec<String>> {
        let (_, input) = inputs
            .iter()
            .find(|(label, input)| input.kind() == self.kind && active.contains(label))?;
        let stats = input.compute(self.table.scope(vp), self.table.x_range_roi);
        Some(row_cells(&stats).to_vec())
    }
}

type Viewport = Option<((f64, f64), (f64, f64))>;

/// silx `_addItemForStatistic`'s layout margins and, in the grid, its spacing.
const STAT_MARGIN: i8 = 2;

/// The width of a statistic's `QLabel`.
fn stat_label_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, label)
}

/// A statistic's `QLabel` in a cell `width` x `height`, centred vertically.
fn stat_label(ui: &mut egui::Ui, label: &str, width: f32, height: f32) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(width, height), layout, |ui| {
        ui.set_min_width(width);
        qt_label(ui, label);
    });
}

fn stat_labels() -> Vec<String> {
    STAT_COLUMNS.iter().map(|n| format!("{n}:")).collect()
}

/// Mirrors silx `BasicGridStatsWidget` (StatsWidget.py:1643): a
/// `name:` label and read-only value per default stat of the active item of
/// one kind, `stats_per_line` pairs per grid row.
#[derive(Clone, Debug)]
pub struct BasicGridStatsWidget {
    core: LineStats,
    stats_per_line: usize,
}

impl BasicGridStatsWidget {
    /// A grid for items of `kind` (`"curve"`, `"image"`, ...), 4 stats per line.
    pub fn new(kind: &'static str) -> Self {
        Self {
            core: LineStats::new(kind),
            stats_per_line: 4,
        }
    }

    /// Stats per grid row (silx `_n_statistics_per_line`).
    pub fn with_stats_per_line(mut self, n: usize) -> Self {
        self.stats_per_line = n.max(1);
        self
    }

    /// Item kind displayed (silx `getKind`).
    pub fn kind(&self) -> &'static str {
        self.core.kind
    }

    /// Change the displayed kind (silx `setKind`); the values are refreshed
    /// by the next [`Self::update`] unless in manual mode.
    pub fn set_kind(&mut self, kind: &'static str) {
        self.core.kind = kind;
    }

    /// Current update mode (silx `getUpdateMode`).
    pub fn update_mode(&self) -> UpdateMode {
        self.core.table.update_mode()
    }

    /// silx `setUpdateMode`.
    pub fn set_update_mode(&mut self, mode: UpdateMode) {
        self.core.table.set_update_mode(mode);
    }

    /// silx `setStatsOnVisibleData`.
    pub fn set_stats_on_visible_data(&mut self, on: bool) {
        self.core.set_on_visible_data(on);
    }

    /// The `name:` labels in display order.
    pub fn labels(&self) -> Vec<String> {
        stat_labels()
    }

    /// The value texts in display order (empty while nothing is shown).
    pub fn values(&self) -> &[String] {
        &self.core.values
    }

    /// Grid `(row, label column, value column)` of stat `i` (silx
    /// `_addStatsWidgetsToLayout`).
    pub fn grid_position(&self, i: usize) -> (usize, usize, usize) {
        let column = i % self.stats_per_line;
        (i / self.stats_per_line, column * 2, column * 2 + 1)
    }

    /// Refresh from the plot's items (silx `_updateItemObserve`): a no-op in
    /// manual mode.
    pub fn update(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        self.core.observe(inputs, active, viewport);
    }

    /// The manual update button (silx `_updateAllStats`).
    pub fn request_update(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        self.core.update_all(inputs, active, viewport);
    }

    /// silx `showControl`.
    pub fn show_control(&mut self, visible: bool) {
        self.core.control_visible = visible;
    }

    /// silx `showRadioButtons` (hidden by default).
    pub fn show_radio_buttons(&mut self, show: bool) {
        self.core.radio_visible = show;
    }

    /// Draw the update control above the label / value grid (silx
    /// `BasicGridStatsWidget` layout), refreshing from the items first
    /// ([`Self::update`]).
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        ui.scope(|ui| self.content(ui, inputs, active, viewport));
    }

    fn content(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        crate::widget::palette::qwidget_defaults(ui);
        self.core.observe(inputs, active, viewport);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            self.core.control_ui(ui, inputs, active, viewport);
        });
        self.grid(ui);
    }
}

impl BasicGridStatsWidget {
    /// silx `_BasicGridStatsWidget`'s `QGridLayout`: each label column as wide
    /// as its widest label, the field columns sharing the rest.
    fn grid(&self, ui: &mut egui::Ui) {
        let labels = self.labels();
        let columns = self.stats_per_line.min(labels.len());
        let label_widths: Vec<f32> = (0..columns)
            .map(|column| {
                labels
                    .iter()
                    .skip(column)
                    .step_by(self.stats_per_line)
                    .map(|label| stat_label_width(ui, label))
                    .fold(0.0, f32::max)
            })
            .collect();
        let height = body_line_edit_height(ui);
        let margin = f32::from(STAT_MARGIN);
        egui::Frame::NONE.inner_margin(STAT_MARGIN).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::splat(margin);
            let gaps = margin * (2 * columns - 1) as f32;
            let fields = ui.available_width() - gaps - label_widths.iter().sum::<f32>();
            let fields = fields.max(0.0).floor() as usize;
            let rows = labels.chunks(self.stats_per_line);
            for (row, values) in rows.zip(self.core.values.chunks(self.stats_per_line)) {
                ui.horizontal(|ui| {
                    for (column, (label, value)) in row.iter().zip(values).enumerate() {
                        stat_label(ui, label, label_widths[column], height);
                        // The first columns take the pixels left over.
                        let width = fields / columns + usize::from(column < fields % columns);
                        read_only_line_edit(ui, value, width as f32);
                    }
                });
            }
        });
    }
}

/// Mirrors silx `BasicLineStatsWidget` (StatsWidget.py:1529): the same
/// `name:` / value pairs as [`BasicGridStatsWidget`] in a wrapping line.
#[derive(Clone, Debug)]
pub struct BasicLineStatsWidget {
    core: LineStats,
}

impl BasicLineStatsWidget {
    /// A line for items of `kind`.
    pub fn new(kind: &'static str) -> Self {
        Self {
            core: LineStats::new(kind),
        }
    }

    /// Item kind displayed (silx `getKind`).
    pub fn kind(&self) -> &'static str {
        self.core.kind
    }

    /// silx `setKind`.
    pub fn set_kind(&mut self, kind: &'static str) {
        self.core.kind = kind;
    }

    /// Current update mode (silx `getUpdateMode`).
    pub fn update_mode(&self) -> UpdateMode {
        self.core.table.update_mode()
    }

    /// silx `setUpdateMode`.
    pub fn set_update_mode(&mut self, mode: UpdateMode) {
        self.core.table.set_update_mode(mode);
    }

    /// silx `setStatsOnVisibleData`.
    pub fn set_stats_on_visible_data(&mut self, on: bool) {
        self.core.set_on_visible_data(on);
    }

    /// The `name:` labels in display order.
    pub fn labels(&self) -> Vec<String> {
        stat_labels()
    }

    /// The value texts in display order.
    pub fn values(&self) -> &[String] {
        &self.core.values
    }

    /// See [`BasicGridStatsWidget::update`].
    pub fn update(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        self.core.observe(inputs, active, viewport);
    }

    /// See [`BasicGridStatsWidget::request_update`].
    pub fn request_update(
        &mut self,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        self.core.update_all(inputs, active, viewport);
    }

    /// silx `showControl`.
    pub fn show_control(&mut self, visible: bool) {
        self.core.control_visible = visible;
    }

    /// silx `showRadioButtons` (hidden by default).
    pub fn show_radio_buttons(&mut self, show: bool) {
        self.core.radio_visible = show;
    }

    /// Draw the wrapping label / value line with the update control after it
    /// (silx `BasicLineStatsWidget` layout), refreshing from the items first
    /// ([`Self::update`]).
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        ui.scope(|ui| self.content(ui, inputs, active, viewport));
    }

    fn content(
        &mut self,
        ui: &mut egui::Ui,
        inputs: &[(&str, StatsInput<'_>)],
        active: &[&str],
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        crate::widget::palette::qwidget_defaults(ui);
        self.core.observe(inputs, active, viewport);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            self.core.control_ui(ui, inputs, active, viewport);
            let line = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
            ui.with_layout(line, |ui| self.line(ui));
        });
    }
}

/// Column headers, matching silx `DEFAULT_STATS` order exactly
/// (StatsWidget.py:1266-1276): min, coords min, max, coords max, COM, mean,
/// std.
const STAT_COLUMNS: [&str; 7] = [
    "min",
    "coords min",
    "max",
    "coords max",
    "COM",
    "mean",
    "std",
];

/// Python `str.capitalize`: first character upper case, the rest lower case.
fn py_capitalize(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first
            .to_uppercase()
            .chain(chars.flat_map(char::to_lowercase))
            .collect()
    })
}

/// Order two cells of a table column. A numeric column compares values, the
/// cells that are no number after all of them: silx's `_FloatItem` raises on
/// those, so this order is ours, and it must be total for `sort_by`.
pub(crate) fn cmp_cells(a: &str, b: &str, numeric: bool) -> std::cmp::Ordering {
    if numeric {
        // `+ 0.0` makes "-0.000" equal "0.000".
        let value = |s: &str| s.parse::<f64>().map_or(f64::NAN, |v| v + 0.0);
        value(a).total_cmp(&value(b))
    } else {
        a.cmp(b)
    }
}

/// Format one table row's cells in [`STAT_COLUMNS`] order.
fn row_cells(stats: &Stats) -> [String; 7] {
    [
        format_stat(stats.min),
        format_coord(stats.coord_min),
        format_stat(stats.max),
        format_coord(stats.coord_max),
        format_coord(stats.com),
        format_stat(stats.mean),
        format_stat(stats.std),
    ]
}

/// Format a coordinate stat (COM / argmin / argmax) exactly as silx renders it:
/// the stat's value is a Python tuple, and `StatFormatter.format` — finding no
/// `numbers.Number` — falls through to `str(tuple)` (statshandler.py:81-84). So
/// a curve coordinate (one axis) shows as a 1-tuple `(x,)` and an image
/// coordinate (two axes) as a 2-tuple `(x, y)`, each element via Python
/// `repr(float)`. Both this table and `ROIStatsWidget` share this formatter.
///
/// `(None, _)` -> `"None"`: silx returns `None` without values
/// (stats.py:816-910) and these stats have no formatter, so `str(None)`.
/// Non-finite components print as `repr` does (`"nan"`, `"inf"`, `"-inf"`) — a
/// NaN COM or a NaN-positioned extremum is visible data, not an undefined stat
/// (R2-11).
pub fn format_coord(coord: ComCoord) -> String {
    match (coord.x, coord.y) {
        (None, _) => "None".to_owned(),
        (Some(x), None) => format!("({},)", python_repr_float(x)),
        (Some(x), Some(y)) => {
            format!("({}, {})", python_repr_float(x), python_repr_float(y))
        }
    }
}

/// Format a float as CPython's `repr(float)` does: the shortest decimal string
/// that round-trips, with a trailing `.0` for integral values and `%g`-style
/// exponential switching (decimal exponent `<= -4` or `> 16`). This is what
/// `str(tuple)` prints for each coordinate component (statshandler.py:84);
/// `nan`, `inf`, `-inf` use CPython's spellings.
pub(crate) fn python_repr_float(v: f64) -> String {
    if v.is_nan() {
        return "nan".to_owned();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0" } else { "0.0" }.to_owned();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    // Rust's `{}` for f64 is the shortest round-tripping decimal, always in
    // fixed (non-exponential) notation — the ideal digit source. Read off the
    // significant digits and the decimal-point position (`decpt`: count of
    // digits left of the point), then re-lay-out per CPython's rules.
    let fixed = format!("{}", v.abs());
    let (int_part, frac_part) = match fixed.split_once('.') {
        Some((i, f)) => (i, f),
        None => (fixed.as_str(), ""),
    };
    let mut decpt = int_part.len() as i32;
    let joined = format!("{int_part}{frac_part}");
    // Strip leading zeros (each lowers decpt by one) and trailing zeros (they
    // leave the point where it is). What remains is the bare significant run:
    // value == 0.<digits> x 10^decpt. `digits` is non-empty (v != 0).
    let after_leading = joined.trim_start_matches('0');
    decpt -= (joined.len() - after_leading.len()) as i32;
    let digits = after_leading.trim_end_matches('0');
    if decpt <= -4 || decpt > 16 {
        // Exponential: d[.ddd]e±XX, exponent decpt-1, min two exponent digits.
        let exp = decpt - 1;
        let mantissa = if digits.len() == 1 {
            digits.to_owned()
        } else {
            format!("{}.{}", &digits[0..1], &digits[1..])
        };
        format!(
            "{sign}{mantissa}e{}{:02}",
            if exp < 0 { "-" } else { "+" },
            exp.abs()
        )
    } else if decpt <= 0 {
        // 0.<zeros><digits>
        format!("{sign}0.{}{digits}", "0".repeat((-decpt) as usize))
    } else if decpt as usize >= digits.len() {
        // Integral value: pad to the point, then CPython's ADD_DOT_0.
        format!(
            "{sign}{digits}{}.0",
            "0".repeat(decpt as usize - digits.len())
        )
    } else {
        // Point falls inside the digit run.
        let (a, b) = digits.split_at(decpt as usize);
        format!("{sign}{a}.{b}")
    }
}

/// Port of silx `StatFormatter.format` with the default `"{0:.3f}"` formatter
/// (statshandler.py:71-84): `None` (silx `None` / `numpy.ma.masked`) ->
/// `"--"`; a NaN/±inf VALUE formats as Python's `"{0:.3f}"` does (`"nan"`,
/// `"inf"`, `"-inf"`) — silx shows `nan` for the mean of NaN-bearing data,
/// `--` only for undefined stats (R2-11).
pub fn format_stat(value: Option<f64>) -> String {
    match value {
        None => "--".to_owned(),
        // Rust `{:.3}` would print "NaN"; Python prints "nan". "inf"/"-inf"
        // already agree between the two.
        Some(v) if v.is_nan() => "nan".to_owned(),
        Some(v) => format!("{v:.3}"),
    }
}

/// Pure significant-digits formatter: round `value` to `digits` significant
/// figures and render without trailing zeros, switching to exponential
/// notation for very large/small magnitudes (mirrors C `%g`).
///
/// `digits` is clamped to `1..=17`. `0.0` formats as `"0"`; non-finite values
/// format as `"--"`.
pub fn format_significant(value: f64, digits: usize) -> String {
    if !value.is_finite() {
        return "--".to_owned();
    }
    if value == 0.0 {
        // C `%g` keeps the sign of negative zero.
        return if value.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let digits = digits.clamp(1, 17);
    // C `%g` decides fixed-vs-exponential from the exponent the value has
    // AFTER rounding to `digits` significant figures, not from the raw value's
    // exponent (`log10().floor()`). Round once via `%e` — which normalizes the
    // mantissa to `[1, 10)` and rounds — and read the exponent back, so a value
    // that carries up across a decade (`9999999.9` → `1e+07`, `9.9999999e-05` →
    // `0.0001`) is classified on its rounded form. (silx `"%.7g"`,
    // PositionInfo.py:315.)
    let sci = format!("{:.*e}", digits - 1, value);
    let exp: i32 = sci
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    // %g switches to exponential when exp < -4 or exp >= precision.
    if exp < -4 || exp >= digits as i32 {
        trim_exponential(&sci)
    } else {
        // Number of fractional digits to reach `digits` significant figures.
        let frac = (digits as i32 - 1 - exp).max(0) as usize;
        let s = format!("{value:.frac$}");
        trim_fraction(&s)
    }
}

/// Format like Python's `f"{value:.{digits}g}"`, including the non-finite
/// spellings CPython prints (`"inf"`, `"-inf"`, `"nan"`).
///
/// Distinct from [`format_significant`], whose `"--"` non-finite rendering
/// matches silx's `PositionInfo`/`valueToString` convention, not raw `%g`. Use
/// this where silx feeds a value straight through `f"{v:.5g}"` — e.g. the
/// `HistogramWidget` stat line (`_StatWidget.setValue`, histogram.py:95), whose
/// mean/std/sum can be ±inf/nan (silx `nanmean`/`nanstd`/`nansum`).
pub fn format_g_python(value: f64, digits: usize) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    format_significant(value, digits)
}

/// Trim trailing zeros (and a dangling decimal point) from a fixed-notation
/// number, matching C `%g`.
fn trim_fraction(s: &str) -> String {
    if !s.contains('.') {
        return s.to_owned();
    }
    let trimmed = s.trim_end_matches('0');
    let trimmed = trimmed.trim_end_matches('.');
    trimmed.to_owned()
}

/// Trim trailing zeros in the mantissa of a Rust `{:e}` string and normalize
/// to a `%g`-style exponent.
fn trim_exponential(s: &str) -> String {
    let Some((mantissa, exp)) = s.split_once('e') else {
        return s.to_owned();
    };
    let mantissa = if mantissa.contains('.') {
        let t = mantissa.trim_end_matches('0');
        t.trim_end_matches('.').to_owned()
    } else {
        mantissa.to_owned()
    };
    // Rust emits `e5` / `e-5`; %g emits `e+05` / `e-05`.
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(rest) => ('-', rest),
        None => ('+', exp.strip_prefix('+').unwrap_or(exp)),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

impl BasicLineStatsWidget {
    /// silx `_BasicLineStatsWidget`'s `FlowLayout`: a label against its field
    /// at the size hint, the pairs 6 px apart (`layoutSpacing` of Fusion).
    fn line(&self, ui: &mut egui::Ui) {
        let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
        let size = spec.size.unwrap_or_default();
        egui::Frame::NONE.inner_margin(STAT_MARGIN).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(6.0);
                for (label, value) in self.labels().iter().zip(&self.core.values) {
                    let width = stat_label_width(ui, label);
                    let pair = egui::vec2(width + size.x, size.y);
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(pair, layout, |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        stat_label(ui, label, width, size.y);
                        read_only_line_edit(ui, value, size.x);
                    });
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_stat_none_is_dashes() {
        assert_eq!(format_stat(None), "--");
    }

    #[test]
    fn format_stat_non_finite_prints_python_spellings() {
        // silx: "{0:.3f}".format applies to the VALUE — nan/inf are data,
        // "--" is only for None/masked (statshandler.py:77-84, R2-11).
        assert_eq!(format_stat(Some(f64::NAN)), "nan");
        assert_eq!(format_stat(Some(f64::INFINITY)), "inf");
        assert_eq!(format_stat(Some(f64::NEG_INFINITY)), "-inf");
    }

    #[test]
    fn format_coord_non_finite_components_visible() {
        let c = ComCoord {
            x: Some(f64::NAN),
            y: Some(f64::NEG_INFINITY),
        };
        // silx str((nan, -inf)) — non-finite components are visible data.
        assert_eq!(format_coord(c), "(nan, -inf)");
    }

    #[test]
    fn format_stat_three_decimals() {
        // silx default formatter "{0:.3f}".
        assert_eq!(format_stat(Some(1.0)), "1.000");
        assert_eq!(format_stat(Some(4.56789)), "4.568");
        assert_eq!(format_stat(Some(-2.5)), "-2.500");
    }

    #[test]
    fn format_significant_zero() {
        assert_eq!(format_significant(0.0, 7), "0");
    }

    #[test]
    fn format_significant_non_finite() {
        assert_eq!(format_significant(f64::NAN, 7), "--");
    }

    #[test]
    fn format_significant_trims_trailing_zeros() {
        // 7 sig figs of 1.5 -> "1.5", not "1.500000".
        assert_eq!(format_significant(1.5, 7), "1.5");
        assert_eq!(format_significant(100.0, 7), "100");
    }

    #[test]
    fn format_significant_rounds_to_digits() {
        // 3 sig figs.
        assert_eq!(format_significant(4.56789, 3), "4.57");
        assert_eq!(format_significant(12345.0, 3), "1.23e+04");
    }

    #[test]
    fn format_significant_small_uses_exponential() {
        // exp < -4 -> exponential.
        assert_eq!(format_significant(0.00001234, 4), "1.234e-05");
    }

    #[test]
    fn format_g_python_keeps_the_sign_of_negative_zero() {
        // CPython: "%g" % -0.0 == "-0", f"{-0.0:.5g}" == "-0".
        assert_eq!(format_g_python(-0.0, 5), "-0");
        assert_eq!(format_g_python(0.0, 5), "0");
    }

    #[test]
    fn format_g_python_matches_python_5g() {
        // Finite: same 5-sig-fig %g as format_significant.
        assert_eq!(format_g_python(1.5, 5), "1.5");
        assert_eq!(format_g_python(0.0000123456, 5), "1.2346e-05");
        assert_eq!(format_g_python(123456.0, 5), "1.2346e+05");
        // Non-finite: CPython's f"{v:.5g}" spellings, NOT format_significant's
        // "--" (which is silx's PositionInfo convention).
        assert_eq!(format_g_python(f64::INFINITY, 5), "inf");
        assert_eq!(format_g_python(f64::NEG_INFINITY, 5), "-inf");
        assert_eq!(format_g_python(f64::NAN, 5), "nan");
        // Contrast: format_significant renders non-finite as "--".
        assert_eq!(format_significant(f64::INFINITY, 5), "--");
    }

    #[test]
    fn format_significant_negative() {
        assert_eq!(format_significant(-42.5, 4), "-42.5");
    }

    #[test]
    fn format_significant_digits_clamped() {
        // digits=0 clamps to 1.
        assert_eq!(format_significant(9.0, 0), "9");
    }

    #[test]
    fn format_significant_decides_notation_after_rounding() {
        // R2-25: C `%g` picks fixed-vs-exponential from the exponent AFTER
        // rounding to `digits` sig figs, not the raw value's exponent.
        // (Cross-checked: python3 -c "print('%.7g' % v)".)
        //
        // 9999999.9: raw exp 6 (< 7 -> would wrongly pick fixed -> "10000000"),
        // but rounds up to 1e7 -> exp 7 -> exponential -> "1e+07".
        assert_eq!(format_significant(9999999.9, 7), "1e+07");
        // 9.9999999e-05: raw exp -5 (< -4 -> would wrongly pick exponential ->
        // "1e-04"), but rounds to 1.000000e-04 -> exp -4 -> fixed -> "0.0001".
        assert_eq!(format_significant(9.9999999e-05, 7), "0.0001");
        // A value that does NOT cross a decade is unaffected.
        assert_eq!(format_significant(1234567.0, 7), "1234567");
        assert_eq!(format_significant(0.0001234567, 7), "0.0001234567");
    }

    #[test]
    fn format_coord_curve_x_only() {
        let c = ComCoord {
            x: Some(2.5),
            y: None,
        };
        // silx str((2.5,)) — a curve coordinate is a 1-tuple (trailing comma).
        assert_eq!(format_coord(c), "(2.5,)");
    }

    #[test]
    fn format_coord_image_xy() {
        let c = ComCoord {
            x: Some(1.0),
            y: Some(3.0),
        };
        // silx str((1.0, 3.0)) — integral floats keep repr's ".0", not "1, 3".
        assert_eq!(format_coord(c), "(1.0, 3.0)");
    }

    #[test]
    fn rows_without_values_show_none_coordinates() {
        // silx table for an empty curve, an empty image and an image limits
        // window collapsed to nothing: "-- | None | -- | None | None | -- | --".
        let expected = ["--", "None", "--", "None", "None", "--", "--"];
        let limits = StatScope::OnLimits {
            x_range: (50.0, 60.0),
            y_range: (50.0, 60.0),
        };
        for stats in [
            Stats::for_curve(&[], &[], StatScope::All),
            Stats::for_image(&[], 0, 0, (0.0, 0.0), (1.0, 1.0), StatScope::All),
            Stats::for_image(&[1.0; 4], 2, 2, (0.0, 0.0), (1.0, 1.0), limits),
        ] {
            assert_eq!(row_cells(&stats), expected);
        }
    }

    #[test]
    fn format_coord_full_precision_not_truncated() {
        // R3-4: silx str((0.12345678901,)) shows full repr, not %.7g's
        // "0.1234568".
        let c = ComCoord {
            x: Some(0.12345678901),
            y: None,
        };
        assert_eq!(format_coord(c), "(0.12345678901,)");
    }

    #[test]
    fn python_repr_float_matches_cpython_repr() {
        // Integral floats keep the trailing ".0".
        assert_eq!(python_repr_float(5.0), "5.0");
        assert_eq!(python_repr_float(100.0), "100.0");
        assert_eq!(python_repr_float(-3.0), "-3.0");
        assert_eq!(python_repr_float(0.0), "0.0");
        assert_eq!(python_repr_float(-0.0), "-0.0");
        // Fractional values render shortest round-trip, full precision.
        assert_eq!(python_repr_float(2.5), "2.5");
        assert_eq!(python_repr_float(0.5), "0.5");
        assert_eq!(python_repr_float(0.12345678901), "0.12345678901");
        assert_eq!(python_repr_float(0.0001), "0.0001");
        // %g-style exponential switch: decpt <= -4 or > 16.
        assert_eq!(python_repr_float(0.00001), "1e-05");
        assert_eq!(python_repr_float(1e20), "1e+20");
        assert_eq!(python_repr_float(1.5e20), "1.5e+20");
        assert_eq!(python_repr_float(1e15), "1000000000000000.0");
        // Non-finite: CPython spellings.
        assert_eq!(python_repr_float(f64::NAN), "nan");
        assert_eq!(python_repr_float(f64::INFINITY), "inf");
        assert_eq!(python_repr_float(f64::NEG_INFINITY), "-inf");
    }

    #[test]
    fn stat_columns_match_silx_default_stats_exactly() {
        // silx DEFAULT_STATS (StatsWidget.py:1266-1276): StatMin, StatCoordMin,
        // StatMax, StatCoordMax, StatCOM, ("mean", numpy.mean),
        // ("std", numpy.std) — no sum, no delta.
        assert_eq!(
            STAT_COLUMNS,
            [
                "min",
                "coords min",
                "max",
                "coords max",
                "COM",
                "mean",
                "std"
            ]
        );
    }

    #[test]
    fn row_cells_render_std_column() {
        // numpy.std of [2, 4, 4, 4, 5, 5, 7, 9] is exactly 2 (population std).
        let ys = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
        let xs: Vec<f64> = (0..ys.len()).map(|i| i as f64).collect();
        let stats = Stats::for_curve(&xs, &ys, StatScope::All);
        let cells = row_cells(&stats);
        assert_eq!(cells.len(), STAT_COLUMNS.len());
        // "std" is the last DEFAULT_STATS column; default "{0:.3f}" format.
        assert_eq!(cells[6], "2.000");
    }

    #[test]
    fn recompute_auto_always_runs() {
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        let xs = [0.0, 1.0, 2.0];
        let ys = [1.0, 2.0, 3.0];
        let inputs: Vec<(&str, StatsInput<'_>)> =
            vec![("c", StatsInput::Curve { xs: &xs, ys: &ys })];
        w.recompute(&inputs, &[], None);
        assert_eq!(w.rows().len(), 1);
        assert_eq!(w.rows()[0].0, "c");
        assert_eq!(w.rows()[0].1.included_count, 3);
    }

    #[test]
    fn x_range_roi_reaches_curve_and_scatter_stats() {
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.set_x_range_roi(Some((1.0, 2.0)));
        let xs = [0.0, 1.0, 2.0, 3.0, f64::NAN];
        let ys = [9.0, 1.0, 2.0, 9.0, 9.0];
        let inputs: Vec<(&str, StatsInput<'_>)> = vec![
            ("c", StatsInput::Curve { xs: &xs, ys: &ys }),
            (
                "s",
                StatsInput::Scatter {
                    xs: &xs,
                    ys: &ys,
                    values: &ys,
                },
            ),
        ];
        w.recompute(&inputs, &[], None);
        // Curve mask drops the NaN x; scatter mask `(x<from)|(x>to)` keeps it.
        assert_eq!(w.rows()[0].1.included_count, 2);
        assert_eq!(w.rows()[1].1.included_count, 3);
        w.set_x_range_roi(None);
        w.recompute(&inputs, &[], None);
        assert_eq!(w.rows()[1].1.included_count, 5);
    }

    #[test]
    fn recompute_manual_waits_for_request() {
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        let xs = [0.0, 1.0];
        let ys = [1.0, 2.0];
        let inputs: Vec<(&str, StatsInput<'_>)> =
            vec![("c", StatsInput::Curve { xs: &xs, ys: &ys })];
        // First call: needs_update is true from new(); recomputes once.
        w.recompute(&inputs, &[], None);
        assert_eq!(w.rows().len(), 1);
        // Mutate inputs and recompute without request: rows stay stale.
        let xs2 = [0.0, 1.0, 2.0, 3.0];
        let ys2 = [1.0, 1.0, 1.0, 1.0];
        let inputs2: Vec<(&str, StatsInput<'_>)> =
            vec![("c", StatsInput::Curve { xs: &xs2, ys: &ys2 })];
        w.recompute(&inputs2, &[], None);
        assert_eq!(w.rows()[0].1.included_count, 2, "should not have refreshed");
        // After explicit request, it refreshes.
        w.request_update();
        w.recompute(&inputs2, &[], None);
        assert_eq!(w.rows()[0].1.included_count, 4);
    }

    /// Two curves `a` and `b`, the second with `b_ys`.
    fn two_curves(b_ys: &'static [f64]) -> [(&'static str, StatsInput<'static>); 2] {
        let curve = |ys| StatsInput::Curve {
            xs: &[0.0, 1.0],
            ys,
        };
        [("a", curve(&[1.0, 2.0])), ("b", curve(b_ys))]
    }

    fn labels(w: &StatsWidget) -> Vec<&str> {
        let mut labels: Vec<&str> = w.rows().iter().map(|(l, _)| l.as_str()).collect();
        labels.sort_unstable();
        labels
    }

    #[test]
    fn manual_refresh_keeps_the_row_of_an_item_hidden_since_the_rebuild() {
        // silx's update action is `_updateAllStats(is_request=True)`: new values
        // for the rows the table already has (StatsWidget.py:928-936).
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        w.recompute(&two_curves(&[5.0, 6.0]), &["b"], None);
        assert_eq!(labels(&w), ["a", "b"]);
        w.request_update();
        w.recompute(&two_curves(&[5.0, 6.0]), &["b"], None);
        assert_eq!(labels(&w), ["a", "b"]);
        assert!(w.rows().iter().any(|(_, s)| s.max == Some(6.0)));
        // A rebuild lists the visible items only.
        w.set_display_only_active_item(true);
        w.set_display_only_active_item(false);
        w.recompute(&two_curves(&[5.0, 6.0]), &["b"], None);
        assert_eq!(labels(&w), ["a"]);
    }

    #[test]
    fn manual_mode_leaves_a_row_hidden_when_its_item_is_shown_again() {
        // `_plotItemChanged` returns before `setRowHidden` in manual mode
        // (StatsWidget.py:756-772).
        let mut w = StatsWidget::new();
        w.recompute(&two_curves(&[3.0, 4.0]), &["b"], None);
        w.set_update_mode(UpdateMode::Manual);
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        assert_eq!(labels(&w), ["a"]);
        w.request_update();
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        assert_eq!(labels(&w), ["a"]);
        w.set_update_mode(UpdateMode::Auto);
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        assert_eq!(labels(&w), ["a", "b"]);
    }

    #[test]
    fn manual_mode_does_not_list_an_item_hidden_at_the_rebuild() {
        // `getItems` lists the visible items (StatsWidget.py:178-183).
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        w.recompute(&two_curves(&[3.0, 4.0]), &["b"], None);
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        w.request_update();
        w.recompute(&two_curves(&[3.0, 4.0]), &[], None);
        assert_eq!(labels(&w), ["a"]);
    }

    #[test]
    fn manual_mode_lists_an_added_item_whatever_its_visibility() {
        // `_addItem` takes every added item and hides no row
        // (StatsWidget.py:774-838).
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        let both = two_curves(&[3.0, 4.0]);
        w.recompute(&both[..1], &[], None);
        w.recompute(&both, &["b"], None);
        assert_eq!(labels(&w), ["a", "b"]);
    }

    #[test]
    fn choosing_the_chosen_item_range_does_not_refresh() {
        // silx `setDisplayOnlyActiveItem` returns when nothing changes.
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        let xs = [0.0, 1.0];
        for only_active in [false, true] {
            w.set_display_only_active_item(only_active);
            w.set_active_items(&["a"]);
            let input = |ys| [("a", StatsInput::Curve { xs: &xs, ys })];
            w.recompute(&input(&[1.0, 2.0]), &[], None);
            w.set_display_only_active_item(only_active);
            w.recompute(&input(&[3.0, 4.0]), &[], None);
            assert_eq!(w.rows()[0].1.max, Some(2.0));
        }
    }

    #[test]
    fn auto_mode_lists_only_visible_items() {
        let mut w = StatsWidget::new();
        let ys = [1.0, 2.0];
        let xs = [0.0, 1.0];
        let inputs: Vec<(&str, StatsInput<'_>)> = vec![
            ("a", StatsInput::Curve { xs: &xs, ys: &ys }),
            ("b", StatsInput::Curve { xs: &xs, ys: &ys }),
        ];
        w.recompute(&inputs, &["b"], None);
        assert_eq!(w.rows().len(), 1);
        assert_eq!(w.rows()[0].0, "a");
    }

    #[test]
    fn manual_mode_keeps_rows_when_the_data_range_option_toggles() {
        // `setStatsOnVisibleData` calls `_updateAllStats`, which returns at once
        // in manual mode (StatsWidget.py:928-931): the shown values stay.
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        let (xs, ys) = ([0.0, 1.0, 2.0, 3.0], [1.0, 2.0, 3.0, 4.0]);
        let inputs: Vec<(&str, StatsInput<'_>)> =
            vec![("c", StatsInput::Curve { xs: &xs, ys: &ys })];
        w.recompute(&inputs, &[], Some(((0.0, 3.0), (0.0, 4.0))));
        assert_eq!(w.rows()[0].1.included_count, 4);
        w.set_on_visible_data(true);
        w.recompute(&inputs, &[], Some(((0.0, 1.0), (0.0, 4.0))));
        assert_eq!(w.rows()[0].1.included_count, 4, "manual: no refresh");
        w.request_update();
        w.recompute(&inputs, &[], Some(((0.0, 1.0), (0.0, 4.0))));
        assert_eq!(w.rows()[0].1.included_count, 2);
    }

    #[test]
    fn manual_all_items_table_ignores_active_item_changes() {
        // Without `displayOnlyActItem` the table is wired to `_plotCurrentChanged`
        // (selection only), not `_updateCurrentItem` (StatsWidget.py:431-437).
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Manual);
        let a = |ys: &'static [f64]| {
            vec![(
                "c",
                StatsInput::Curve {
                    xs: &[0.0, 1.0],
                    ys,
                },
            )]
        };
        w.recompute(&a(&[1.0, 2.0]), &[], None);
        w.set_active_items(&["c"]);
        w.recompute(&a(&[1.0, 9.0]), &[], None);
        assert_eq!(w.rows()[0].1.max, Some(2.0), "all-items manual: stale");
        // In active-only mode the same change rebuilds the table.
        w.set_display_only_active_item(true);
        w.recompute(&a(&[1.0, 9.0]), &[], None);
        assert_eq!(w.rows()[0].1.max, Some(9.0));
    }

    #[test]
    fn manual_mode_still_adds_and_removes_rows() {
        // `_addItem` computes the new row's stats at once and `_removeItem`
        // drops the row, whatever the update mode (StatsWidget.py:780-856);
        // only the rows already shown go stale.
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.set_update_mode(UpdateMode::Manual);
        let a = |ys: &'static [f64]| StatsInput::Curve {
            xs: &[0.0, 1.0],
            ys,
        };
        w.recompute(
            &[("a", a(&[1.0, 2.0])), ("gone", a(&[1.0, 2.0]))],
            &[],
            None,
        );
        assert_eq!(w.rows().len(), 2);
        w.recompute(&[("a", a(&[1.0, 9.0])), ("b", a(&[5.0, 7.0]))], &[], None);
        let rows: Vec<_> = w.rows().iter().map(|r| (r.0.as_str(), r.1.max)).collect();
        assert_eq!(rows, [("a", Some(2.0)), ("b", Some(7.0))]);
    }

    #[test]
    fn sorting_a_formatted_stat_column_compares_floats_not_text() {
        // StatsTable sorts (setSortingEnabled(True)); StatFormatter's
        // `_FloatItem.__lt__` orders by float value (statshandler.py:50-58),
        // so "9.000" < "10.000" although "10.000" < "9.000" as text.
        let mut w = StatsWidget::new();
        let a = |ys: &'static [f64]| StatsInput::Curve {
            xs: &[0.0, 1.0],
            ys,
        };
        let inputs = [
            ("b", a(&[0.0, 10.0])),
            ("a", a(&[0.0, 9.0])),
            ("c", a(&[0.0, 100.0])),
        ];
        let legends = |w: &StatsWidget| -> Vec<String> {
            (0..w.rows().len())
                .map(|i| w.row_texts(i)[0].clone())
                .collect()
        };
        w.recompute(&inputs, &[], None);
        assert_eq!(legends(&w), ["b", "a", "c"], "as added");
        w.sort_by_column(Some((4, true)));
        assert_eq!(legends(&w), ["a", "b", "c"]);
        w.sort_by_column(Some((4, false)));
        assert_eq!(legends(&w), ["c", "b", "a"]);
        // Legend column: plain text order. The sort survives a recompute.
        w.sort_by_column(Some((0, true)));
        w.recompute(&inputs, &[], None);
        assert_eq!(legends(&w), ["a", "b", "c"]);
    }

    #[test]
    fn the_table_is_drawn_as_a_qtablewidget() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(300.0, 200.0))
            .build_ui_state(
                |ui, w: &mut StatsWidget| {
                    let curve = || StatsInput::Curve {
                        xs: &[0.0, 1.0],
                        ys: &[0.0, 1.0],
                    };
                    w.ui(ui, &[("a", curve()), ("b", curve())], &[], None);
                },
                StatsWidget::new(),
            );
        h.run();
        h.run();
        let centre = |label: &str| h.get_by_label(label).rect().center();
        // 30 px rows under numbered row headers; cells never wrap, so a
        // narrow widget scrolls its columns.
        assert_eq!(centre("b").y - centre("a").y, 30.0);
        assert_eq!(centre("2").y - centre("1").y, 30.0);
        assert!(centre("Std").x > 300.0, "{:?}", centre("Std"));
        // A click anywhere on a row selects it, on a header sorts.
        h.get_by_label("2").click();
        h.run();
        h.get_by_label("Legend").click();
        h.run();
        assert_eq!(h.state().sort, Some((0, true)));
    }

    /// Qt's table makes its first cell current when it gains focus and frames
    /// it (qabstractitemview.cpp:2329); a click moves the current cell.
    #[test]
    fn the_first_cell_is_current_once_the_window_has_focus() {
        let ctx = egui::Context::default();
        let mut w = StatsWidget::new();
        let frame = |focused: bool, w: &mut StatsWidget| {
            let input = egui::RawInput {
                focused,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 200.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let curve = || StatsInput::Curve {
                    xs: &[0.0, 1.0],
                    ys: &[0.0, 1.0],
                };
                w.ui(ui, &[("a", curve()), ("b", curve())], &[], None);
            });
            out.textures_delta.clear();
        };
        frame(false, &mut w);
        frame(false, &mut w);
        assert_eq!(w.current.current(), None);
        frame(true, &mut w);
        assert_eq!(w.current.current(), Some(&("a".to_owned(), 0)));
    }

    #[test]
    fn a_click_moves_the_current_cell() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 200.0))
            .build_ui_state(
                |ui, w: &mut StatsWidget| {
                    let curve = || StatsInput::Curve {
                        xs: &[0.0, 1.0],
                        ys: &[0.0, 1.0],
                    };
                    w.ui(ui, &[("a", curve()), ("b", curve())], &[], None);
                },
                StatsWidget::new(),
            );
        h.run();
        assert_eq!(h.state().current.current(), Some(&("a".to_owned(), 0)));
        h.get_by_label("b").click();
        h.run();
        assert_eq!(h.state().current.current(), Some(&("b".to_owned(), 0)));
    }

    /// The current cell belongs to its item: a sort moves it with the row.
    #[test]
    fn the_current_cell_follows_its_item_through_a_sort() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(500.0, 200.0))
            .build_ui_state(
                |ui, w: &mut StatsWidget| {
                    let curve = || StatsInput::Curve {
                        xs: &[0.0, 1.0],
                        ys: &[0.0, 1.0],
                    };
                    w.ui(ui, &[("b", curve()), ("a", curve())], &[], None);
                },
                StatsWidget::new(),
            );
        h.run();
        let frame_y = |h: &egui_kittest::Harness<'_, StatsWidget>| {
            let tint = egui::Color32::from_rgba_unmultiplied(44, 109, 150, 94);
            h.output()
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Rect(r) if r.stroke.color == tint => Some(r.rect.center().y),
                    _ => None,
                })
                .expect("a framed cell")
        };
        let centre = |h: &egui_kittest::Harness<'_, StatsWidget>, l: &str| {
            h.get_by_label(l).rect().center().y
        };
        assert_eq!(frame_y(&h), centre(&h, "b"));
        h.get_by_label("Legend").click();
        h.run();
        assert!(centre(&h, "a") < centre(&h, "b"), "sorted ascending");
        assert_eq!(frame_y(&h), centre(&h, "b"));
    }

    #[test]
    fn a_new_table_keeps_item_order() {
        // StatsTable.setStats replaces the columns of a sorting-enabled table,
        // leaving the sort indicator past the last one: rows are as added.
        let mut w = StatsWidget::new();
        let a = |ys: &'static [f64]| StatsInput::Curve {
            xs: &[0.0, 1.0],
            ys,
        };
        let inputs = [
            ("b", a(&[0.0, 1.0])),
            ("a", a(&[0.0, 1.0])),
            ("c", a(&[0.0, 1.0])),
        ];
        w.recompute(&inputs, &[], None);
        let legends: Vec<String> = (0..w.rows().len())
            .map(|i| w.row_texts(i)[0].clone())
            .collect();
        assert_eq!(legends, ["b", "a", "c"]);
    }

    #[test]
    fn update_mode_change_is_reported_once_and_only_on_change() {
        // `setUpdateMode` emits `sigUpdateModeChanged` only when the mode
        // differs (StatsWidget.py:535-538, 974-975).
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        assert_eq!(w.take_update_mode_change(), None);
        w.set_update_mode(UpdateMode::Manual);
        assert_eq!(w.take_update_mode_change(), Some(UpdateMode::Manual));
        assert_eq!(w.take_update_mode_change(), None);
        w.set_update_mode(UpdateMode::Manual);
        assert_eq!(w.take_update_mode_change(), None);
    }

    #[test]
    fn recompute_on_visible_data_clips() {
        let mut w = StatsWidget::new();
        w.set_on_visible_data(true);
        let xs = [0.0, 1.0, 2.0, 3.0, 4.0];
        let ys = [10.0, 20.0, 30.0, 40.0, 50.0];
        let inputs: Vec<(&str, StatsInput<'_>)> =
            vec![("c", StatsInput::Curve { xs: &xs, ys: &ys })];
        // Viewport x in [1,3] keeps 3 points.
        w.recompute(&inputs, &[], Some(((1.0, 3.0), (-1e9, 1e9))));
        assert_eq!(w.rows()[0].1.included_count, 3);
        // Without viewport given, on-visible falls back to All.
        w.request_update();
        w.recompute(&inputs, &[], None);
        assert_eq!(w.rows()[0].1.included_count, 5);
    }

    #[test]
    fn recompute_image_input() {
        let mut w = StatsWidget::new();
        let data = [1.0, 2.0, 3.0, 9.0];
        let inputs: Vec<(&str, StatsInput<'_>)> = vec![(
            "img",
            StatsInput::Image {
                data: &data,
                width: 2,
                height: 2,
                origin: (0.0, 0.0),
                scale: (1.0, 1.0),
            },
        )];
        w.recompute(&inputs, &[], None);
        let s = &w.rows()[0].1;
        assert_eq!(s.max, Some(9.0));
        // argmax at col=1,row=1 -> coords (1,1).
        assert_eq!(s.coord_max.x, Some(1.0));
        assert_eq!(s.coord_max.y, Some(1.0));
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;

    fn items<'a>() -> Vec<(&'a str, StatsInput<'a>)> {
        vec![
            (
                "c",
                StatsInput::Curve {
                    xs: &[0.0, 1.0],
                    ys: &[1.0, 3.0],
                },
            ),
            (
                "i",
                StatsInput::Image {
                    data: &[1.0, 2.0, 3.0, 4.0],
                    width: 2,
                    height: 2,
                    origin: (0.0, 0.0),
                    scale: (1.0, 1.0),
                },
            ),
        ]
    }

    #[test]
    fn legend_and_kind_columns_lead_the_table() {
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.recompute(&items(), &[], None);
        let cols = w.columns();
        assert_eq!(&cols[..3], ["Legend", "Kind", "Min"]);
        assert_eq!(&w.row_texts(0)[..3], ["c", "curve", "1.000"]);
        assert_eq!(&w.row_texts(1)[..2], ["i", "image"]);
    }

    #[test]
    fn active_item_only_lists_just_the_active_row() {
        let mut w = StatsWidget::new();
        w.set_display_only_active_item(true);
        w.set_active_items(&["i"]);
        w.recompute(&items(), &[], None);
        assert_eq!(w.rows().len(), 1);
        assert_eq!(w.rows()[0].0, "i");
        w.set_active_items(&[]);
        w.recompute(&items(), &[], None);
        assert!(w.rows().is_empty());
        w.set_display_only_active_item(false);
        w.recompute(&items(), &[], None);
        assert_eq!(w.rows().len(), 2);
    }

    #[test]
    fn active_item_only_lists_one_active_item_per_kind() {
        // `_PlotWidgetWrapper.getSelectedItems` returns the active curve,
        // image and scatter together (StatsWidget.py:185-193).
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.set_display_only_active_item(true);
        w.set_active_items(&["c", "i"]);
        w.recompute(&items(), &[], None);
        let legends: Vec<_> = w.rows().iter().map(|r| r.0.as_str()).collect();
        assert_eq!(legends, ["c", "i"]);
    }

    #[test]
    fn active_item_only_mode_has_no_row_selection() {
        // setDisplayOnlyActiveItem(True) -> NoSelection and a rebuilt table
        // (StatsWidget.py:965-972): clicks select nothing, nothing is current.
        let mut w = StatsWidget::new();
        w.select_row("c");
        w.take_selection_change();
        w.set_display_only_active_item(true);
        assert_eq!(w.selected(), None);
        w.select_row("i");
        assert_eq!(w.selected(), None);
        assert_eq!(w.take_selection_change(), None);
        w.set_display_only_active_item(false);
        w.select_row("i");
        assert_eq!(w.take_selection_change(), Some("i".to_owned()));
    }

    #[test]
    fn clicking_a_row_selects_it_once_for_the_plot() {
        let mut w = StatsWidget::new();
        w.select_row("c");
        assert_eq!(w.selected(), Some("c"));
        assert_eq!(w.take_selection_change(), Some("c".to_owned()));
        assert_eq!(w.take_selection_change(), None);
        w.set_selected(Some("i"));
        assert_eq!(w.take_selection_change(), None, "plot-driven, not a click");
        w.select_row("i");
        assert_eq!(w.take_selection_change(), None, "already selected");
    }

    /// silx `_plotCurrentChanged` (StatsWidget.py:702-712): in the all-items
    /// table the item the plot makes current takes the selection, and no
    /// current item clears it.
    #[test]
    fn the_selection_follows_the_plots_active_item() {
        let mut w = StatsWidget::new();
        w.set_active_items(&["c"]);
        assert_eq!(w.selected(), None, "the plot as the widget finds it");
        w.set_active_items(&["c", "i"]);
        assert_eq!(w.selected(), Some("i"));
        w.set_active_items(&["c"]);
        w.set_active_items(&["c", "i"]);
        w.set_active_items(&["c", "i"]);
        assert_eq!(w.selected(), Some("i"));
        w.select_row("c");
        w.set_active_items(&["c", "i"]);
        assert_eq!(w.selected(), Some("c"), "nothing changed in the plot");
        w.set_active_items(&["i"]);
        assert_eq!(w.selected(), None);
        assert_eq!(w.take_selection_change(), None, "the plot moved on");
        w.set_display_only_active_item(true);
        w.set_active_items(&["c"]);
        assert_eq!(w.selected(), None);
    }

    #[test]
    fn headers_are_python_capitalized_stat_names() {
        // StatsTable.setStats: `QTableWidgetItem(stat.name.capitalize())`
        // (StatsWidget.py:627); str.capitalize lowercases everything after the
        // first character, so "COM" shows as "Com".
        let mut w = StatsWidget::new();
        w.add_custom_stat(CustomStat::new("Peak WIDTH", |_, _| None));
        assert_eq!(
            w.columns(),
            [
                "Legend",
                "Kind",
                "Min",
                "Coords min",
                "Max",
                "Coords max",
                "Com",
                "Mean",
                "Std",
                "Peak width"
            ]
        );
    }

    #[test]
    fn tooltips_follow_stat_description_and_get_tool_tip() {
        // Header: `StatBase.description` (only COM has one, stats.py:987);
        // cells: `StatBase.getToolTip` (stats.py:958, 979, 1011).
        let mut w = StatsWidget::new();
        w.add_custom_stat(CustomStat::new("k", |_, _| None).with_description("d"));
        w.recompute(&items(), &[], None);
        let headers: Vec<_> = (0..w.columns().len())
            .map(|c| w.header_tooltip(c))
            .collect();
        assert_eq!(
            headers,
            [
                None,
                None,
                None,
                None,
                None,
                None,
                Some("Center of mass"),
                None,
                None,
                Some("d")
            ]
        );
        let cells: Vec<_> = (0..w.columns().len()).map(|c| w.cell_tooltip(c)).collect();
        assert_eq!(
            cells,
            [
                None,
                None,
                None,
                Some("Coordinates of the first minimum value of the data"),
                None,
                Some("Coordinates of the first maximum value of the data"),
                Some("Compute the center of mass of the dataset"),
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn custom_stat_without_formatter_prints_python_str() {
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.add_custom_stat(CustomStat::new("twice max", |input, scope| match input {
            StatsInput::Curve { xs, ys } => Stats::for_curve(xs, ys, scope).max.map(|m| 2.0 * m),
            _ => None,
        }));
        w.recompute(&items(), &[], None);
        assert_eq!(w.columns().last().unwrap(), "Twice max");
        // No formatter: silx `StatsHandler.format` returns `str(val)`.
        assert_eq!(w.row_texts(0).last().unwrap(), "6.0");
        assert_eq!(w.row_texts(1).last().unwrap(), "None");
    }

    #[test]
    fn an_empty_description_shows_no_header_tooltip() {
        use egui_kittest::kittest::Queryable;
        for (description, shown) in [("what", true), ("", false)] {
            let mut widget = StatsWidget::new();
            widget
                .add_custom_stat(CustomStat::new("own", |_, _| None).with_description(description));
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(1600.0, 400.0))
                .build_ui(move |ui| widget.ui(ui, &items(), &[], None));
            h.get_by_label("Own").hover();
            // Past egui's tooltip delay.
            for _ in 0..8 {
                h.step();
            }
            let tooltip = h.ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .iter()
                    .any(|layer| layer.order == egui::Order::Tooltip)
            });
            assert_eq!(tooltip, shown, "{description:?}");
        }
    }

    #[test]
    fn custom_stat_is_not_computed_for_incompatible_kinds() {
        // Stats.calculate stores None for a kind outside
        // `stat.compatibleKinds` (stats.py:92-96) without calling it.
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.add_custom_stat(
            CustomStat::new("one", |_, _| Some(1.0))
                .with_kinds(&["image", "scatter"])
                .with_fixed_decimals(3),
        );
        w.recompute(&items(), &[], None);
        assert_eq!(w.row_texts(0).last().unwrap(), "--", "curve");
        assert_eq!(w.row_texts(1).last().unwrap(), "1.000", "image");
    }

    #[test]
    fn a_formatted_custom_stat_sorts_by_value() {
        // silx puts `_FloatItem` in every column that has a formatter
        // (StatsWidget.py:806-808, statshandler.py:44-60).
        let ys = |v: &'static [f64]| StatsInput::Curve { xs: &[0.0], ys: v };
        let mut w = StatsWidget::new();
        w.add_custom_stat(
            CustomStat::new("first", |input, _| match input {
                StatsInput::Curve { ys, .. } => ys.first().copied(),
                _ => None,
            })
            .with_fixed_decimals(3),
        );
        let inputs = [
            ("ten", ys(&[10.0])),
            ("none", ys(&[])),
            ("nine", ys(&[9.0])),
        ];
        w.sort_by_column(Some((9, true)));
        w.recompute(&inputs, &[], None);
        let legends = |w: &StatsWidget| [0, 1, 2].map(|i| w.row_texts(i).swap_remove(0));
        assert_eq!(legends(&w), ["nine", "ten", "none"]);
        w.sort_by_column(Some((9, false)));
        assert_eq!(legends(&w), ["none", "ten", "nine"]);
    }

    #[test]
    fn custom_stat_with_a_formatter_uses_fixed_decimals_and_dashes() {
        // `StatFormatter()` is "{0:.3f}" and renders None as "--"
        // (statshandler.py:71-84).
        let mut w = StatsWidget::new();
        w.sort_by_column(None); // these cases read rows in item order
        w.add_custom_stat(
            CustomStat::new("twice max", |input, scope| match input {
                StatsInput::Curve { xs, ys } => {
                    Stats::for_curve(xs, ys, scope).max.map(|m| 2.0 * m)
                }
                _ => None,
            })
            .with_fixed_decimals(3),
        );
        w.recompute(&items(), &[], None);
        assert_eq!(w.row_texts(0).last().unwrap(), "6.000");
        assert_eq!(w.row_texts(1).last().unwrap(), "--");
    }

    fn curve_and_image<'a>() -> Vec<(&'a str, StatsInput<'a>)> {
        items()
    }

    #[test]
    fn basic_grid_labels_positions_and_values() {
        // `_addItemForStatistic`: label "<name>:"; `_addStatsWidgetsToLayout`:
        // (row, col*2) label and (row, col*2+1) value with 4 per line.
        let mut w = BasicGridStatsWidget::new("curve");
        assert_eq!(
            w.labels(),
            [
                "min:",
                "coords min:",
                "max:",
                "coords max:",
                "COM:",
                "mean:",
                "std:"
            ]
        );
        assert_eq!(w.grid_position(0), (0, 0, 1));
        assert_eq!(w.grid_position(3), (0, 6, 7));
        assert_eq!(w.grid_position(4), (1, 0, 1));
        let items = curve_and_image();
        w.update(&items, &["c", "i"], None);
        // ys = [1, 3] at xs = [0, 1]: min 1 at x=0, max 3 at x=1, mean 2.
        assert_eq!(
            w.values(),
            [
                "1.000", "(0.0,)", "3.000", "(1.0,)", "(0.75,)", "2.000", "1.000"
            ]
        );
        // Only the active item of the displayed kind counts.
        w.update(&items, &["i"], None);
        assert!(w.values().iter().all(String::is_empty));
        w.set_kind("image");
        w.update(&items, &["i"], None);
        assert_eq!(w.values()[0], "1.000");
    }

    #[test]
    fn basic_line_manual_mode_waits_for_request_and_keeps_values() {
        let mut w = BasicLineStatsWidget::new("curve");
        w.set_update_mode(UpdateMode::Manual);
        let items = curve_and_image();
        w.update(&items, &["c"], None);
        assert!(
            w.values().iter().all(String::is_empty),
            "manual: no auto refresh"
        );
        w.request_update(&items, &["c"], None);
        assert_eq!(w.values()[0], "1.000");
        // `_updateAllStats` leaves the texts alone when no item is active.
        w.request_update(&items, &[], None);
        assert_eq!(w.values()[0], "1.000");
        w.set_update_mode(UpdateMode::Auto);
        w.update(&items, &[], None);
        assert!(w.values().iter().all(String::is_empty));
    }
    #[test]
    fn basic_line_refreshes_on_the_data_range_toggle_even_in_manual_mode() {
        // `_BaseLineStatsWidget._updateAllStats` has no manual-mode guard and
        // `setStatsOnVisibleData` calls it (StatsWidget.py:475-489, 1416-1427).
        let mut w = BasicLineStatsWidget::new("curve");
        w.set_update_mode(UpdateMode::Manual);
        let items = curve_and_image();
        w.request_update(&items, &["c"], None);
        let before = w.values().to_vec();
        w.set_stats_on_visible_data(true);
        let vp = Some(((100.0, 101.0), (100.0, 101.0)));
        w.update(&items, &["c"], vp);
        assert_ne!(w.values(), before, "refreshed without a request");
    }

    /// silx's `_OptionsWidget` is a toolbar of 16 px icon buttons, the visible
    /// range before the full one, with a 6 px separator between the two pairs
    /// (StatsWidget.py:1069-1135).
    #[test]
    fn the_options_are_silxs_toolbar() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 300.0))
            .build_ui_state(
                |ui, widget: &mut StatsWidget| widget.ui(ui, &[], &[], None),
                StatsWidget::new(),
            );
        h.run();
        let rects = [
            "All items",
            "Active items only",
            "Use the visible data range",
            "Use the full data range",
        ]
        .map(|name| h.get_by_label(name).rect());
        for rect in rects {
            assert_eq!(rect.size(), egui::vec2(24.0, 23.0));
        }
        let gaps = [1, 2, 3].map(|i| rects[i].left() - rects[i - 1].right());
        assert_eq!(gaps, [1.0, 8.0, 1.0]);
    }

    /// silx `UpdateModeWidget` (StatsWidget.py:986-1008): an icon-only
    /// `QPushButton` at the right, inside the layout's 9px margin.
    #[test]
    fn the_refresh_button_is_an_icon_push_button_at_the_right() {
        use egui_kittest::kittest::Queryable;
        for grid in [true, false] {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(900.0, 200.0))
                .build_ui_state(
                    move |ui, state: &mut (BasicGridStatsWidget, BasicLineStatsWidget, f32)| {
                        state.2 = ui.max_rect().right();
                        if grid {
                            state.0.ui(ui, &[], &[], None);
                        } else {
                            state.1.ui(ui, &[], &[], None);
                        }
                    },
                    (
                        BasicGridStatsWidget::new("curve"),
                        BasicLineStatsWidget::new("curve"),
                        0.0,
                    ),
                );
            h.run();
            let rect = h.get_by_label("update statistics").rect();
            assert_eq!(rect.size(), egui::vec2(34.0, 24.0), "grid {grid}");
            assert_eq!(h.state().2 - rect.right(), 9.0, "grid {grid}");
        }
    }

    /// silx `_addItemForStatistic` (StatsWidget.py:1380-1382): a `QLabel` and
    /// a read-only `QLineEdit` per statistic, 2 px margins and spacing in the
    /// grid with the fields sharing the width, size hints in the flow line.
    #[test]
    fn the_values_are_read_only_line_edits() {
        use egui_kittest::kittest::Queryable;
        #[derive(Default)]
        struct Seen {
            right: f32,
            hint: egui::Vec2,
        }
        for grid in [true, false] {
            let mut widgets = (
                BasicGridStatsWidget::new("curve"),
                BasicLineStatsWidget::new("curve"),
            );
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(900.0, 300.0))
                .build_ui_state(
                    move |ui, seen: &mut Seen| {
                        seen.right = ui.max_rect().right();
                        let spec = crate::widget::form::LineEditSpec::FLOAT_EDIT;
                        seen.hint = spec.at_size_hint(ui).size.expect("sized");
                        if grid {
                            widgets.0.ui(ui, &[], &[], None);
                        } else {
                            widgets.1.ui(ui, &[], &[], None);
                        }
                    },
                    Seen::default(),
                );
            h.run();
            let (right, hint) = (h.state().right, h.state().hint);
            let fields: Vec<egui::Rect> = h
                .get_all_by_role(egui::accesskit::Role::TextInput)
                .map(|n| n.rect())
                .collect();
            assert_eq!(fields.len(), STAT_COLUMNS.len(), "grid {grid}");
            let min = h.get_by_label("min:").rect();
            if grid {
                // The first column is as wide as "COM:", under "min:".
                let com = h.get_by_label("COM:").rect();
                assert_eq!(fields[0].left() - com.left(), com.width() + 2.0);
                assert_eq!(com.left(), min.left());
                assert_eq!(fields[4].left(), fields[0].left());
                assert_eq!(fields[4].top() - fields[0].top(), hint.y + 2.0);
                assert_eq!(right - fields[3].right(), 2.0);
                for field in &fields {
                    assert!(
                        (field.width() - fields[0].width()).abs() <= 1.0,
                        "{field:?}"
                    );
                }
            } else {
                assert_eq!(fields[0].left(), min.right());
                for field in &fields {
                    assert_eq!(field.width(), hint.x);
                }
                let next = h.get_by_label("coords min:").rect();
                assert_eq!(next.left() - fields[0].right(), 6.0);
            }
        }
    }

    /// silx names a statistic in a `QLabel` and shows it in a read-only
    /// `QLineEdit` (StatsWidget.py:1380-1382); the host's labels keep egui's
    /// selection.
    #[test]
    fn only_the_statistic_values_are_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, widget: &mut BasicLineStatsWidget| {
                    widget.ui(ui, &[], &[], None);
                    ui.label("host");
                },
                BasicLineStatsWidget::new("curve"),
            );
        h.run();
        let name = h.state().labels()[0].clone();
        let mut cursor_over = |label: &str| {
            h.get_by_label(label).hover();
            h.run();
            h.output().platform_output.cursor_icon
        };
        assert_eq!(cursor_over(&name), egui::CursorIcon::Default);
        assert_eq!(cursor_over("host"), egui::CursorIcon::Text);
    }
}
