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

use crate::core::backend::ItemHandle;
use crate::core::roi::Roi;
use crate::widget::roi_stats::RoiStats;
// silx's `ROIStatsWidget` renders coordinate stats through the same
// `StatFormatter` -> `str(tuple)` path as the main stats table, so both share
// one coordinate formatter (`(x,)` / `(x, y)`, Python `repr` components,
// `None` without values) rather than the divergent `{:.3}`/bare-1-tuple copy this crate
// used to carry.
use crate::widget::stats_widget::{UpdateMode, cmp_cells, format_coord, format_stat};

/// One ROI's row in the ROI-stats table: a display label plus the statistics
/// reduced over the item inside that ROI.
#[derive(Clone, Debug, PartialEq)]
pub struct RoiStatsRow {
    /// Legend of the row's item (silx "Legend" column, `getLabel`).
    pub legend: String,
    /// Kind of the row's item: `curve`, `image`, `scatter` or `histogram`
    /// (silx "Kind" column, `getKind`).
    pub kind: String,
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
    /// The (item, ROI) couples shown, one row each (silx `addItem`).
    pairs: Vec<RoiStatsPair>,
    update_mode: UpdateMode,
    /// A refresh was requested (silx `_updateAllStats(is_request=True)`).
    refresh_requested: bool,
    /// ROIs (label, geometry) the rows were last computed for.
    roi_snapshot: Vec<(String, Roi)>,
    /// The couples the rows were last computed for.
    computed_pairs: Vec<RoiStatsPair>,
    /// Each item's data revision the rows were last computed for.
    item_revisions: Vec<(ItemHandle, u64)>,
    /// The open "add item/roi" dialog (silx `_addRoiStatsItem`).
    pub(crate) dialog: Option<RoiItemCoupleDialog>,
    /// Selected row (silx `setSelectionBehavior(SelectRows)`).
    selected: Option<usize>,
    /// Header sort state (silx `setSortingEnabled(True)`): the column and
    /// whether ascending. Qt starts at section 0, descending, and re-applies
    /// it on every update.
    sort: Option<(usize, bool)>,
}

impl Default for RoiStatsWidget {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            stats: RoiStat::DEFAULT.to_vec(),
            pairs: Vec::new(),
            update_mode: UpdateMode::Auto,
            refresh_requested: false,
            roi_snapshot: Vec::new(),
            computed_pairs: Vec::new(),
            item_revisions: Vec::new(),
            dialog: None,
            selected: None,
            sort: Some((0, false)),
        }
    }
}

/// The rows a feed must recompute ([`RoiStatsWidget::take_refresh`]).
pub(crate) struct Dirty {
    all: bool,
    /// Couples without a row yet.
    added: bool,
    items: Vec<ItemHandle>,
}

/// Keep the elements whose index is not marked `false`.
fn retain_at<T>(list: &mut Vec<T>, kept: &[bool]) {
    let mut kept = kept.iter();
    list.retain(|_| kept.next() != Some(&false));
}

impl Dirty {
    pub(crate) fn includes(&self, item: ItemHandle) -> bool {
        self.all || self.items.contains(&item)
    }

    pub(crate) fn any(&self) -> bool {
        self.all || self.added || !self.items.is_empty()
    }
}

/// One (plot item, ROI) couple of the table (silx `ROIStatsItemHelper`). The
/// ROI is named by its label, as silx finds it by `getName` (`_getRoi`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoiStatsPair {
    /// The plot item the statistics are computed on.
    pub item: ItemHandle,
    /// Label of the ROI the statistics are limited to.
    pub roi: String,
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

    /// Whether silx's cell has a formatter, hence sorts by value.
    fn is_numeric(self) -> bool {
        !matches!(self, RoiStat::Com | RoiStat::CoordMin | RoiStat::CoordMax)
    }

    fn cell(self, stats: &RoiStats) -> String {
        // silx's sum of a fully masked selection is `masked`, not zero.
        let summed = |v: f64| format_stat((stats.count > 0).then_some(v));
        match self {
            RoiStat::N => stats.count.to_string(),
            RoiStat::Min => format_stat(stats.min),
            RoiStat::Max => format_stat(stats.max),
            RoiStat::Mean => format_stat(stats.mean),
            RoiStat::Sum => summed(stats.sum),
            RoiStat::Integral => summed(stats.integral),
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

    /// The couples shown, in row order.
    pub fn pairs(&self) -> &[RoiStatsPair] {
        &self.pairs
    }

    /// Append a couple; `false` when it is already present (silx logs "Item
    /// is already present"). Validity against a plot is checked by
    /// [`PlotWidget::add_roi_stats_item`].
    ///
    /// [`PlotWidget::add_roi_stats_item`]: crate::widget::high_level::PlotWidget::add_roi_stats_item
    pub(crate) fn push_pair(&mut self, pair: RoiStatsPair) -> bool {
        if self.pairs.contains(&pair) {
            return false;
        }
        self.pairs.push(pair);
        true
    }

    /// The update mode (silx `ROIStatsWidget._setUpdateMode`).
    pub fn update_mode(&self) -> UpdateMode {
        self.update_mode
    }

    /// In [`UpdateMode::Manual`] the rows follow changes of their ROIs and
    /// explicit [`Self::request_update`] calls, not item data changes (silx
    /// `_updateAllStats`, `_plotItemChanged`).
    pub fn set_update_mode(&mut self, mode: UpdateMode) {
        self.update_mode = mode;
    }

    /// Recompute the rows at the next feed whatever the mode (silx
    /// `_updateAllStats(is_request=True)`).
    pub fn request_update(&mut self) {
        self.refresh_requested = true;
    }

    /// The geometry the labelled ROI had at the last refresh.
    pub(crate) fn held_roi(&self, label: &str) -> Option<Roi> {
        self.roi_snapshot
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, roi)| roi.clone())
    }

    /// Which rows the next feed must recompute, given the ROIs and the item
    /// data revisions as they are now (silx `_updateAllStats`,
    /// `_plotItemChanged`, `_addItem`); consumes a pending request. A request,
    /// or a change of a ROI a row uses, recomputes every row; a data change
    /// recomputes the changed item's rows, in [`UpdateMode::Auto`] only. A new
    /// couple has no row yet, so it is computed in either mode.
    pub(crate) fn take_refresh(
        &mut self,
        rois: Vec<(String, Roi)>,
        revisions: Vec<(ItemHandle, u64)>,
    ) -> Dirty {
        let old_rois = std::mem::replace(&mut self.roi_snapshot, rois);
        let moved = self.computed_pairs.iter().any(|pair| {
            let of = |rois: &[(String, Roi)]| {
                rois.iter()
                    .find(|(label, _)| *label == pair.roi)
                    .map(|(_, roi)| roi.clone())
            };
            of(&old_rois) != of(&self.roi_snapshot)
        });
        let requested = std::mem::take(&mut self.refresh_requested);
        let added = self.pairs.len() > self.computed_pairs.len();
        self.computed_pairs.clone_from(&self.pairs);
        let old = std::mem::replace(&mut self.item_revisions, revisions);
        let changed: Vec<ItemHandle> = self
            .item_revisions
            .iter()
            .filter(|entry| !old.contains(entry))
            .map(|(item, _)| *item)
            .collect();
        Dirty {
            all: requested || moved,
            added,
            items: if self.update_mode == UpdateMode::Auto {
                changed
            } else {
                Vec::new()
            },
        }
    }

    /// Remove the couple of the selected row (silx `_removeCurrentRow`).
    /// `false` when no row is selected.
    pub fn remove_selected_row(&mut self) -> bool {
        let Some(i) = self.selected.filter(|&i| i < self.pairs.len()) else {
            return false;
        };
        let mut index = 0..;
        self.retain_pairs(|_| index.next() != Some(i));
        true
    }

    /// Drop the couples `keep` rejects, and their rows. The only removal, so
    /// `computed_pairs` and the rows stay a prefix of `pairs`.
    pub(crate) fn retain_pairs(&mut self, keep: impl FnMut(&RoiStatsPair) -> bool) {
        let kept: Vec<bool> = self.pairs.iter().map(keep).collect();
        retain_at(&mut self.pairs, &kept);
        retain_at(&mut self.computed_pairs, &kept);
        retain_at(&mut self.rows, &kept);
        self.selected = self.selected.and_then(|s| match kept.get(s) {
            Some(false) => None,
            _ => Some(s - kept.iter().take(s).filter(|k| !**k).count()),
        });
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
        [row.legend.clone(), row.kind.clone(), row.label.clone()]
            .into_iter()
            .chain(self.stats.iter().map(|s| s.cell(&row.stats)))
            .collect()
    }

    /// Data-row indices in display order, column 0 descending until a header is
    /// clicked (stable): numeric stat columns by value (silx `_FloatItem`),
    /// the others by cell text (`QTableWidgetItem`).
    pub fn display_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        if let Some((col, ascending)) = self.sort {
            let numeric = col
                .checked_sub(3)
                .and_then(|i| self.stats.get(i))
                .is_some_and(|s| s.is_numeric());
            let texts: Vec<String> = (0..self.rows.len())
                .map(|i| self.row_texts(i).swap_remove(col))
                .collect();
            order.sort_by(|&a, &b| {
                let ord = cmp_cells(&texts[a], &texts[b], numeric);
                if ascending { ord } else { ord.reverse() }
            });
        }
        order
    }

    /// A click on the header of column `col` (Qt `QHeaderView` sort indicator):
    /// a new column sorts ascending, the sorted column flips its order.
    pub fn sort_by_column(&mut self, col: usize) {
        self.sort = match self.sort {
            Some((c, ascending)) if c == col => Some((c, !ascending)),
            _ => Some((col, true)),
        };
    }

    /// The sorted column and whether it is ascending, .
    pub fn sort_indicator(&self) -> Option<(usize, bool)> {
        self.sort
    }

    /// Render the ROI-stats table with [`Self::columns`] (silx ROIStatsWidget
    /// stat columns incl. `StatCOM`/`StatCoordMin`/`StatCoordMax`); numeric cells use
    /// the shared [`format_stat`] formatting (silx-style significant digits, `-`
    /// for an empty selection), coordinate cells use `format_coord`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.scope(|ui| self.content(ui));
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        crate::widget::palette::qwidget_defaults(ui);
        let mut clicked = None;
        let mut sort_clicked = None;
        let order = self.display_order();
        egui::Grid::new("roi_stats_grid")
            .striped(true)
            .show(ui, |ui| {
                for (col, title) in self.columns().into_iter().enumerate() {
                    let header = ui
                        .horizontal(|ui| {
                            let header = ui.add(
                                egui::Label::new(egui::RichText::new(title).strong())
                                    .sense(egui::Sense::click()),
                            );
                            if let Some((c, ascending)) = self.sort
                                && c == col
                            {
                                ui.label(if ascending { "▲" } else { "▼" });
                            }
                            header
                        })
                        .inner;
                    if header.clicked() {
                        sort_clicked = Some(col);
                    }
                    if let Some(tip) = self.header_tooltip(col) {
                        header.on_hover_text(tip);
                    }
                }
                ui.end_row();

                for i in order {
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
        if let Some(col) = sort_clicked {
            self.sort_by_column(col);
        }
        if let Some(i) = clicked {
            self.select_row(i);
        }
    }
}

/// What a ROI measures, deciding which item kinds it can be paired with (silx
/// `_GetROIItemCoupleDialog._getCompatibleRois`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoupleRoiKind {
    /// A 2D region (silx `RegionOfInterest`): pairs with image and scatter.
    Area,
    /// An x-span ROI (silx `CurvesROIWidget.ROI`): pairs with curve and
    /// histogram.
    Span,
}

/// The outcome of [`RoiItemCoupleDialog::ui`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoupleDialogResult {
    /// OK: the chosen item legend and ROI name.
    Accepted {
        legend: String,
        roi: String,
    },
    Cancelled,
}

/// The dialog asking which item and ROI to display stats for (silx
/// `_GetROIItemCoupleDialog`): a kind, an item and a ROI combo box, with OK and
/// Cancel.
pub struct RoiItemCoupleDialog {
    /// Kinds with at least one visible item and one compatible ROI, with
    /// those items' legends and ROI names.
    kinds: Vec<(&'static str, Vec<String>, Vec<String>)>,
    kind: usize,
    item: usize,
    roi: usize,
}

impl RoiItemCoupleDialog {
    /// The item kinds silx lists, in its order.
    const KINDS: [&'static str; 4] = ["curve", "image", "scatter", "histogram"];

    /// Build the dialog from the plot's visible `(kind, legend)` items and its
    /// `(name, kind)` ROIs. `None` when no kind has both (silx logs
    /// "no couple item/roi detected" and rejects).
    pub fn new(items: &[(&str, String)], rois: &[(String, CoupleRoiKind)]) -> Option<Self> {
        let kinds: Vec<_> = Self::KINDS
            .into_iter()
            .filter_map(|kind| {
                let wanted = match kind {
                    "image" | "scatter" => CoupleRoiKind::Area,
                    _ => CoupleRoiKind::Span,
                };
                let legends: Vec<String> = items
                    .iter()
                    .filter(|(k, _)| *k == kind)
                    .map(|(_, legend)| legend.clone())
                    .collect();
                let names: Vec<String> = rois
                    .iter()
                    .filter(|(_, k)| *k == wanted)
                    .map(|(name, _)| name.clone())
                    .collect();
                (!legends.is_empty() && !names.is_empty()).then_some((kind, legends, names))
            })
            .collect();
        (!kinds.is_empty()).then_some(Self {
            kinds,
            kind: 0,
            item: 0,
            roi: 0,
        })
    }

    /// The selected kind (`curve`, `image`, `scatter` or `histogram`).
    pub fn kind(&self) -> &'static str {
        self.kinds[self.kind].0
    }

    /// The kinds offered by the kind combo box.
    pub fn kinds(&self) -> Vec<&'static str> {
        self.kinds.iter().map(|(k, _, _)| *k).collect()
    }

    /// Select kind `i`; the item and ROI combo boxes are refilled and reset to
    /// their first entry (silx `_updateValidItemAndRoi`).
    pub fn select_kind(&mut self, i: usize) {
        if i < self.kinds.len() {
            self.kind = i;
            self.item = 0;
            self.roi = 0;
        }
    }

    /// Legends in the item combo box for the selected kind.
    pub fn items(&self) -> &[String] {
        &self.kinds[self.kind].1
    }

    /// ROI names in the ROI combo box for the selected kind.
    pub fn rois(&self) -> &[String] {
        &self.kinds[self.kind].2
    }

    /// Select item `i` / ROI `j` of the current kind.
    pub fn select(&mut self, item: usize, roi: usize) {
        if item < self.items().len() && roi < self.rois().len() {
            self.item = item;
            self.roi = roi;
        }
    }

    /// The chosen `(legend, roi name)` (silx `getItem` / `getROI`).
    pub fn couple(&self) -> (&str, &str) {
        (&self.items()[self.item], &self.rois()[self.roi])
    }

    /// Draw the three combo boxes and the OK / Cancel buttons.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<CoupleDialogResult> {
        ui.scope(|ui| self.content(ui)).inner
    }

    fn content(&mut self, ui: &mut egui::Ui) -> Option<CoupleDialogResult> {
        crate::widget::palette::qwidget_defaults(ui);
        let mut kind = self.kind;
        let (mut item, mut roi) = (self.item, self.roi);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("couple_kind")
                .selected_text(self.kinds[self.kind].0)
                .show_ui(ui, |ui| {
                    for (i, (name, _, _)) in self.kinds.iter().enumerate() {
                        ui.selectable_value(&mut kind, i, *name);
                    }
                });
            egui::ComboBox::from_id_salt("couple_item")
                .selected_text(&self.items()[self.item])
                .show_ui(ui, |ui| {
                    for (i, legend) in self.items().iter().enumerate() {
                        ui.selectable_value(&mut item, i, legend);
                    }
                });
            egui::ComboBox::from_id_salt("couple_roi")
                .selected_text(&self.rois()[self.roi])
                .show_ui(ui, |ui| {
                    for (i, name) in self.rois().iter().enumerate() {
                        ui.selectable_value(&mut roi, i, name);
                    }
                });
        });
        if kind != self.kind {
            self.select_kind(kind);
        } else {
            self.select(item, roi);
        }
        let mut result = None;
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                let (legend, roi) = self.couple();
                result = Some(CoupleDialogResult::Accepted {
                    legend: legend.to_owned(),
                    roi: roi.to_owned(),
                });
            }
            if ui.button("Cancel").clicked() {
                result = Some(CoupleDialogResult::Cancelled);
            }
        });
        result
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
    fn sorts_by_legend_descending_from_the_start_and_keeps_the_sort_on_update() {
        use egui_kittest::kittest::Queryable;
        let row = |legend: &str| RoiStatsRow {
            legend: legend.to_owned(),
            kind: String::new(),
            label: format!("roi-{legend}"),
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
        w.set_rows(vec![row("b"), row("c"), row("a")]);
        // Qt: header at section 0, descending, applied by setSortingEnabled.
        assert_eq!(w.sort_indicator(), Some((0, false)));
        assert_eq!(w.display_order(), [1, 0, 2], "c, b, a");
        w.set_rows(vec![row("a"), row("d"), row("b")]);
        assert_eq!(w.display_order(), [1, 2, 0], "an update re-sorts: d, b, a");
        let mut h = egui_kittest::Harness::new_ui_state(|ui, w: &mut RoiStatsWidget| w.ui(ui), w);
        h.run();
        h.get_by_label("Legend").click();
        h.run();
        assert_eq!(h.state().display_order(), [0, 2, 1], "same column flips");
        h.get_by_label("N").click();
        h.run();
        assert_eq!(
            h.state().display_order(),
            [0, 1, 2],
            "new column: ascending"
        );
        h.state_mut().set_rows(vec![row("z"), row("y"), row("x")]);
        assert_eq!(h.state().sort_indicator(), Some((3, true)));
        h.run();
        h.get_by_label("roi-y").click();
        h.run();
        assert_eq!(h.state().selected_row(), Some(1), "selection is a data row");
    }

    #[test]
    fn clicking_a_cell_selects_its_whole_row() {
        use egui_kittest::kittest::Queryable;
        let row = |label: &str| RoiStatsRow {
            legend: String::new(),
            kind: String::new(),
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

    fn couple_fixture() -> RoiItemCoupleDialog {
        RoiItemCoupleDialog::new(
            &[
                ("curve", "c1".to_owned()),
                ("image", "i1".to_owned()),
                ("image", "i2".to_owned()),
                ("scatter", "s1".to_owned()),
            ],
            &[
                ("area".to_owned(), CoupleRoiKind::Area),
                ("span".to_owned(), CoupleRoiKind::Span),
            ],
        )
        .unwrap()
    }

    #[test]
    fn couple_dialog_pairs_kinds_with_compatible_rois() {
        let mut d = couple_fixture();
        // histogram has no item -> not offered (silx filters empty kinds).
        assert_eq!(d.kinds(), ["curve", "image", "scatter"]);
        assert_eq!(
            (d.items(), d.rois()),
            (&["c1".to_owned()][..], &["span".to_owned()][..])
        );
        d.select_kind(1);
        assert_eq!(d.items(), ["i1", "i2"]);
        assert_eq!(d.rois(), ["area"]);
        d.select(1, 0);
        assert_eq!(d.couple(), ("i2", "area"));
        d.select_kind(2);
        assert_eq!(d.couple(), ("s1", "area"), "item resets on kind change");
    }

    #[test]
    fn couple_dialog_is_rejected_without_a_valid_couple() {
        // An image but only a span ROI: nothing pairs.
        assert!(
            RoiItemCoupleDialog::new(
                &[("image", "i".to_owned())],
                &[("span".to_owned(), CoupleRoiKind::Span)],
            )
            .is_none()
        );
    }

    #[test]
    fn couple_dialog_ok_returns_the_choice_and_cancel_none() {
        use egui_kittest::kittest::Queryable;
        for (button, want) in [
            (
                "OK",
                CoupleDialogResult::Accepted {
                    legend: "c1".to_owned(),
                    roi: "span".to_owned(),
                },
            ),
            ("Cancel", CoupleDialogResult::Cancelled),
        ] {
            let mut h = egui_kittest::Harness::new_ui_state(
                |ui, st: &mut (RoiItemCoupleDialog, Option<CoupleDialogResult>)| {
                    if let Some(r) = st.0.ui(ui) {
                        st.1 = Some(r);
                    }
                },
                (couple_fixture(), None),
            );
            h.run();
            h.get_by_label(button).click();
            h.run();
            assert_eq!(h.state().1, Some(want));
        }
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
            legend: String::new(),
            kind: String::new(),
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
        assert_eq!(w.row_texts(0), ["", "", "r", "4.000", "2", "None"]);
    }

    #[test]
    fn an_empty_selection_has_no_sum() {
        // silx ROIStatsWidget, ROI outside the data: the sum column is "--"
        // (`numpy.ma.masked`), with and without a formatter.
        let mut w = RoiStatsWidget::new();
        w.set_stats(vec![RoiStat::N, RoiStat::Sum, RoiStat::Integral]);
        let outside = Roi::VRange { x: (10.0, 20.0) };
        w.set_rows(vec![RoiStatsRow {
            legend: String::new(),
            kind: String::new(),
            label: "r".to_owned(),
            stats: crate::widget::roi_stats::curve_roi_stats(&outside, &[1.0], &[2.0]),
        }]);
        assert_eq!(w.row_texts(0), ["", "", "r", "0", "--", "--"]);
    }

    #[test]
    fn a_numeric_column_sorts_by_value() {
        // silx puts `_FloatItem` in every column that has a formatter
        // (ROIStatsWidget.py:323-327, statshandler.py:44-60).
        let row = |label: &str, ys: &[f64]| RoiStatsRow {
            legend: String::new(),
            kind: String::new(),
            label: label.to_owned(),
            stats: crate::widget::roi_stats::curve_roi_stats(
                &Roi::VRange { x: (0.0, 1.0) },
                &[0.0],
                ys,
            ),
        };
        let mut w = RoiStatsWidget::new();
        w.set_stats(vec![RoiStat::Max]);
        w.set_rows(vec![
            row("ten", &[10.0]),
            row("none", &[]),
            row("nine", &[9.0]),
        ]);
        w.sort_by_column(3);
        assert_eq!(w.display_order(), [2, 0, 1], "9, 10, --");
    }

    #[test]
    fn a_feed_recomputes_only_what_silx_does() {
        use crate::{CurveData, PlotWidget};
        use egui::Color32;
        use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};

        let rs = create_render_state(default_wgpu_setup(), Default::default());
        crate::install(&rs);
        let mut p = PlotWidget::new(&rs, 0);
        let x = [0.0, 1.0, 2.0];
        let a = p.add_curve(&x, &[1.0; 3], Color32::RED);
        let b = p.add_curve(&x, &[2.0; 3], Color32::RED);
        let used = p.add_roi(Roi::VRange { x: (0.0, 2.0) });
        let unused = p.add_roi(Roi::VRange { x: (0.0, 2.0) });
        let mut w = RoiStatsWidget::new();
        w.set_stats(vec![RoiStat::Sum]);
        w.set_update_mode(UpdateMode::Manual);
        let sums = |p: &PlotWidget, w: &mut RoiStatsWidget| {
            p.feed_roi_stats(w);
            (0..w.rows().len())
                .map(|i| w.row_texts(i).swap_remove(3))
                .collect::<Vec<_>>()
        };
        assert!(p.add_roi_stats_item(&mut w, a, used));
        assert_eq!(sums(&p, &mut w), ["3.000"]);
        p.update_curve_data(a, &CurveData::new(x.to_vec(), vec![5.0; 3], Color32::RED));

        // silx `_addItem` computes the new row only (ROIStatsWidget.py:342).
        assert!(p.add_roi_stats_item(&mut w, b, used));
        assert_eq!(sums(&p, &mut w), ["3.000", "6.000"]);
        // It connects to the ROIs of its rows only (`_registerROI`).
        p.rois_mut()[unused].roi = Roi::VRange { x: (0.0, 1.0) };
        p.add_roi(Roi::VRange { x: (0.0, 1.0) });
        assert_eq!(sums(&p, &mut w), ["3.000", "6.000"]);
        // `_removeItem` and `removeRow` recompute nothing.
        w.select_row(1);
        assert!(w.remove_selected_row());
        assert_eq!(sums(&p, &mut w), ["3.000"]);
        assert!(p.add_roi_stats_item(&mut w, b, used));
        assert_eq!(sums(&p, &mut w), ["3.000", "6.000"]);
        w.select_row(1);
        assert!(p.remove_roi_stats_item(&mut w, a, "ROI 0"));
        assert_eq!(w.selected_row(), Some(0), "the selection stays on its row");
        assert!(p.add_roi_stats_item(&mut w, a, used));
        assert_eq!(sums(&p, &mut w), ["6.000", "15.000"]);
        // A change of a row's ROI recomputes every row.
        p.update_curve_data(b, &CurveData::new(x.to_vec(), vec![1.0; 3], Color32::RED));
        p.rois_mut()[used].roi = Roi::VRange { x: (0.0, 1.0) };
        assert_eq!(sums(&p, &mut w), ["2.000", "10.000"]);
    }

    #[test]
    fn row_texts_follow_the_columns() {
        let mut w = RoiStatsWidget::new();
        w.set_rows(vec![RoiStatsRow {
            legend: "img".to_owned(),
            kind: "image".to_owned(),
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
                "None", "None"
            ]
        );
    }

    /// silx's headers are `QTableWidgetItem`s, whose text cannot be selected.
    #[test]
    fn the_header_text_is_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, widget: &mut RoiStatsWidget| widget.ui(ui),
            RoiStatsWidget::new(),
        );
        h.run();
        h.get_by_label("Legend").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }
}
