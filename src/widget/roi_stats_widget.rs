//! A table of per-ROI statistics over a plot item, mirroring silx
//! [`ROIStatsWidget`]: one row per region of interest with count / min / max /
//! mean / sum / integral, computed by the pure reductions in
//! [`crate::widget::roi_stats`] (`image_roi_stats` / `curve_roi_stats`).
//!
//! The rows are filled by [`PlotWidget::feed_roi_stats`] /
//! [`PlotWidget::show_roi_stats_widget`] from the active item's retained data,
//! so the table follows the active image / curve and the live ROI list. The
//! widget itself only renders the rows it was given, so the
//! row-building is GPU-free and unit-tested via
//! [`PlotWidget::feed_roi_stats`]'s helper.
//!
//! [`ROIStatsWidget`]: https://www.silx.org/doc/silx/latest/modules/gui/plot/roistatswidget.html
//! [`PlotWidget::feed_roi_stats`]: crate::widget::high_level::PlotWidget::feed_roi_stats
//! [`PlotWidget::show_roi_stats_widget`]: crate::widget::high_level::PlotWidget::show_roi_stats_widget

use crate::widget::roi_stats::RoiStats;
// silx's `ROIStatsWidget` renders coordinate stats through the same
// `StatFormatter` -> `str(tuple)` path as the main stats table, so both share
// one coordinate formatter (`(x,)` / `(x, y)`, Python `repr` components, `--`
// for undefined) rather than the divergent `{:.3}`/bare-1-tuple copy this crate
// used to carry.
use crate::widget::stats_widget::{format_coord, format_stat};

/// One ROI's row in the ROI-stats table: a display label plus the statistics
/// reduced over the item inside that ROI.
#[derive(Clone, Debug, PartialEq)]
pub struct RoiStatsRow {
    /// Display label for the ROI (its name, or `ROI {index}` when unnamed).
    pub label: String,
    /// Reduced statistics of the item's samples inside the ROI.
    pub stats: RoiStats,
}

/// A per-ROI statistics table (silx `ROIStatsWidget`).
///
/// Holds the rows computed from the active item + ROI list and renders them as
/// a grid of [`Self::columns`]. Fill it via
/// [`PlotWidget::feed_roi_stats`] (or render+fill in one call with
/// [`PlotWidget::show_roi_stats_widget`]); [`Self::ui`] draws the current rows.
///
/// [`PlotWidget::feed_roi_stats`]: crate::widget::high_level::PlotWidget::feed_roi_stats
/// [`PlotWidget::show_roi_stats_widget`]: crate::widget::high_level::PlotWidget::show_roi_stats_widget
pub struct RoiStatsWidget {
    rows: Vec<RoiStatsRow>,
    stats: Vec<RoiStat>,
    /// Legend and kind of the item the rows reduce (silx "Legend" and "Kind"
    /// columns, `_plotWrapper.getLabel` / `getKind`).
    legend: String,
    kind: String,
    /// Selected row (silx `setSelectionBehavior(SelectRows)`).
    selected: Option<usize>,
}

impl Default for RoiStatsWidget {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            stats: RoiStat::DEFAULT.to_vec(),
            legend: String::new(),
            kind: String::new(),
            selected: None,
        }
    }
}

/// A statistic column of the ROI-stats table, chosen by the caller through
/// [`RoiStatsWidget::set_stats`] (silx `ROIStatsWidget.setStats`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoiStat {
    /// Number of samples in the ROI.
    N,
    /// Smallest sample.
    Min,
    /// Largest sample.
    Max,
    /// Arithmetic mean.
    Mean,
    /// Sum of the samples.
    Sum,
    /// Integral over the ROI.
    Integral,
    /// Center of mass.
    Com,
    /// Coordinates of the first minimum.
    CoordMin,
    /// Coordinates of the first maximum.
    CoordMax,
}

impl RoiStat {
    /// The columns shown until the caller sets its own list.
    pub const DEFAULT: [RoiStat; 9] = [
        RoiStat::N,
        RoiStat::Min,
        RoiStat::Max,
        RoiStat::Mean,
        RoiStat::Sum,
        RoiStat::Integral,
        RoiStat::Com,
        RoiStat::CoordMin,
        RoiStat::CoordMax,
    ];

    /// Column header: the stat name through Python `str.capitalize`
    /// (ROIStatsWidget.py:378).
    fn title(self) -> &'static str {
        match self {
            RoiStat::N => "N",
            RoiStat::Min => "Min",
            RoiStat::Max => "Max",
            RoiStat::Mean => "Mean",
            RoiStat::Sum => "Sum",
            RoiStat::Integral => "Integral",
            RoiStat::Com => "Com",
            RoiStat::CoordMin => "Coords min",
            RoiStat::CoordMax => "Coords max",
        }
    }

    /// Header tooltip (silx `StatBase.description`; only COM has one).
    fn header_tooltip(self) -> Option<&'static str> {
        match self {
            RoiStat::Com => Some("Center of mass"),
            _ => None,
        }
    }

    /// Cell tooltip (silx `StatBase.getToolTip`).
    fn cell_tooltip(self) -> Option<&'static str> {
        match self {
            RoiStat::Com => Some("Compute the center of mass of the dataset"),
            RoiStat::CoordMin => Some("Coordinates of the first minimum value of the data"),
            RoiStat::CoordMax => Some("Coordinates of the first maximum value of the data"),
            _ => None,
        }
    }

    fn cell(self, stats: &RoiStats) -> String {
        match self {
            RoiStat::N => stats.count.to_string(),
            RoiStat::Min => format_stat(stats.min),
            RoiStat::Max => format_stat(stats.max),
            RoiStat::Mean => format_stat(stats.mean),
            RoiStat::Sum => format_stat(Some(stats.sum)),
            RoiStat::Integral => format_stat(Some(stats.integral)),
            RoiStat::Com => format_coord(stats.com),
            RoiStat::CoordMin => format_coord(stats.coord_min),
            RoiStat::CoordMax => format_coord(stats.coord_max),
        }
    }
}

impl RoiStatsWidget {
    /// Create an empty ROI-stats table.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current rows (one per ROI), as last filled.
    pub fn rows(&self) -> &[RoiStatsRow] {
        &self.rows
    }

    /// Replace the rows shown by the table (called by
    /// [`PlotWidget::feed_roi_stats`]).
    ///
    /// [`PlotWidget::feed_roi_stats`]: crate::widget::high_level::PlotWidget::feed_roi_stats
    pub fn set_rows(&mut self, rows: Vec<RoiStatsRow>) {
        self.rows = rows;
        if self.selected.is_some_and(|i| i >= self.rows.len()) {
            self.selected = None;
        }
    }

    /// The selected row, if any.
    pub fn selected_row(&self) -> Option<usize> {
        self.selected
    }

    /// Select row `i` (the whole row, as silx `SelectRows`).
    pub fn select_row(&mut self, i: usize) {
        self.selected = (i < self.rows.len()).then_some(i);
    }

    /// Replace the stat columns (silx `ROIStatsWidget.setStats`); the `Legend`,
    /// `Kind` and `Roi` columns always come first.
    pub fn set_stats(&mut self, stats: Vec<RoiStat>) {
        self.stats = stats;
    }

    /// Set the item the rows reduce: its legend and kind (`curve`, `image`,
    /// `scatter` or `histogram`), shown in the leading "Legend" and "Kind"
    /// columns.
    pub fn set_item(&mut self, legend: impl Into<String>, kind: impl Into<String>) {
        self.legend = legend.into();
        self.kind = kind.into();
    }

    /// The stat columns, in display order.
    pub fn stats(&self) -> &[RoiStat] {
        &self.stats
    }

    /// The column headers: `Legend`, `Kind`, `Roi` (silx
    /// `_LEGEND/_KIND/_ROI_HEADER_DATA.title()`), then each
    /// stat of [`Self::stats`] through Python `str.capitalize` as `setStats`
    /// titles them (ROIStatsWidget.py:378).
    pub fn columns(&self) -> Vec<&'static str> {
        ["Legend", "Kind", "Roi"]
            .into_iter()
            .chain(self.stats.iter().map(|s| s.title()))
            .collect()
    }

    /// Tooltip of the header of column `col` of [`Self::columns`]: silx
    /// `stat.description`; the Legend, Kind and Roi columns have none.
    pub fn header_tooltip(&self, col: usize) -> Option<&'static str> {
        col.checked_sub(3)
            .and_then(|i| self.stats.get(i))
            .and_then(|s| s.header_tooltip())
    }

    /// Tooltip of the cells of column `col` (silx `stat.getToolTip(kind)`).
    pub fn cell_tooltip(&self, col: usize) -> Option<&'static str> {
        col.checked_sub(3)
            .and_then(|i| self.stats.get(i))
            .and_then(|s| s.cell_tooltip())
    }

    /// The cell texts of row `i` in [`Self::columns`] order.
    pub fn row_texts(&self, i: usize) -> Vec<String> {
        let row = &self.rows[i];
        [self.legend.clone(), self.kind.clone(), row.label.clone()]
            .into_iter()
            .chain(self.stats.iter().map(|s| s.cell(&row.stats)))
            .collect()
    }

    /// Render the ROI-stats table with [`Self::columns`] (silx ROIStatsWidget
    /// stat columns incl. `StatCOM`/`StatCoordMin`/`StatCoordMax`); numeric cells use
    /// the shared [`format_stat`] formatting (silx-style significant digits, `-`
    /// for an empty selection), coordinate cells use `format_coord`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        egui::Grid::new("roi_stats_grid")
            .striped(true)
            .show(ui, |ui| {
                for (col, title) in self.columns().into_iter().enumerate() {
                    let header = ui.strong(title);
                    if let Some(tip) = self.header_tooltip(col) {
                        header.on_hover_text(tip);
                    }
                }
                ui.end_row();

                for i in 0..self.rows.len() {
                    for (col, cell) in self.row_texts(i).into_iter().enumerate() {
                        let label = ui.selectable_label(self.selected == Some(i), cell);
                        if label.clicked() {
                            clicked = Some(i);
                        }
                        if let Some(tip) = self.cell_tooltip(col) {
                            label.on_hover_text(tip);
                        }
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = clicked {
            self.select_row(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::stats::ComCoord;

    #[test]
    fn headers_are_python_capitalized_stat_names() {
        assert_eq!(
            RoiStatsWidget::new().columns(),
            [
                "Legend",
                "Kind",
                "Roi",
                "N",
                "Min",
                "Max",
                "Mean",
                "Sum",
                "Integral",
                "Com",
                "Coords min",
                "Coords max"
            ]
        );
    }

    #[test]
    fn tooltips_follow_silx_stat_description_and_get_tool_tip() {
        let w = RoiStatsWidget::new();
        let col = |name: &str| w.columns().iter().position(|c| *c == name).unwrap();
        // Header: only COM has a `description` (stats.py:987).
        assert_eq!(w.header_tooltip(col("Com")), Some("Center of mass"));
        assert_eq!(w.header_tooltip(col("Min")), None);
        assert_eq!(w.header_tooltip(col("Roi")), None);
        // Cells: `getToolTip` of COM / coords min / coords max.
        assert_eq!(
            w.cell_tooltip(col("Com")),
            Some("Compute the center of mass of the dataset")
        );
        assert_eq!(
            w.cell_tooltip(col("Coords min")),
            Some("Coordinates of the first minimum value of the data")
        );
        assert_eq!(
            w.cell_tooltip(col("Coords max")),
            Some("Coordinates of the first maximum value of the data")
        );
        assert_eq!(w.cell_tooltip(col("Sum")), None);
    }

    #[test]
    fn clicking_a_cell_selects_its_whole_row() {
        use egui_kittest::kittest::Queryable;
        let row = |label: &str| RoiStatsRow {
            label: label.to_owned(),
            stats: RoiStats {
                count: 1,
                min: Some(1.0),
                max: Some(1.0),
                mean: Some(1.0),
                sum: 1.0,
                integral: 1.0,
                com: ComCoord::NONE,
                coord_min: ComCoord::NONE,
                coord_max: ComCoord::NONE,
            },
        };
        let mut w = RoiStatsWidget::new();
        w.set_rows(vec![row("first"), row("second")]);
        assert_eq!(w.selected_row(), None);
        let mut h = egui_kittest::Harness::new_ui_state(|ui, w: &mut RoiStatsWidget| w.ui(ui), w);
        h.run();
        h.get_by_label("second").click();
        h.run();
        assert_eq!(h.state().selected_row(), Some(1));
        h.state_mut().set_rows(vec![row("only")]);
        assert_eq!(h.state().selected_row(), None, "stale selection is dropped");
    }

    #[test]
    fn columns_come_from_the_caller_supplied_stats() {
        // silx `ROIStatsWidget.setStats`: the caller's list decides the
        // columns and their order, after the leading `Roi` column.
        let mut w = RoiStatsWidget::new();
        w.set_stats(vec![RoiStat::Sum, RoiStat::N, RoiStat::CoordMax]);
        assert_eq!(
            w.columns(),
            ["Legend", "Kind", "Roi", "Sum", "N", "Coords max"]
        );
        w.set_rows(vec![RoiStatsRow {
            label: "r".to_owned(),
            stats: RoiStats {
                count: 2,
                min: Some(1.0),
                max: Some(3.0),
                mean: Some(2.0),
                sum: 4.0,
                integral: 4.0,
                com: ComCoord::NONE,
                coord_min: ComCoord::NONE,
                coord_max: ComCoord::NONE,
            },
        }]);
        assert_eq!(w.row_texts(0), ["", "", "r", "4.000", "2", "--"]);
    }

    #[test]
    fn row_texts_follow_the_columns() {
        let mut w = RoiStatsWidget::new();
        w.set_item("img", "image");
        w.set_rows(vec![RoiStatsRow {
            label: "r".to_owned(),
            stats: RoiStats {
                count: 2,
                min: Some(1.0),
                max: Some(3.0),
                mean: Some(2.0),
                sum: 4.0,
                integral: 4.0,
                com: ComCoord {
                    x: Some(0.5),
                    y: None,
                },
                coord_min: ComCoord::NONE,
                coord_max: ComCoord::NONE,
            },
        }]);
        let cells = w.row_texts(0);
        assert_eq!(cells.len(), w.columns().len());
        assert_eq!(
            cells,
            [
                "img", "image", "r", "2", "1.000", "3.000", "2.000", "4.000", "4.000", "(0.5,)",
                "--", "--"
            ]
        );
    }
}
