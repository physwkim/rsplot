//! A table of per-ROI raw/net counts and raw/net area over the active curve,
//! mirroring silx [`CurvesROIWidget`]: one row per curve ROI with `From` / `To`
//! / `Raw Counts` / `Net Counts` / `Raw Area` / `Net Area`, computed by the pure
//! [`curve_roi_counts`] reduction in [`crate::widget::roi_stats`].
//!
//! The rows are filled by [`PlotWidget::feed_curves_roi_stats`] /
//! [`PlotWidget::show_curves_roi_widget`] from the active item's retained curve
//! data, so the table follows the active curve and the live ROI list. Only ROIs
//! with an `x`-span (silx's 1D `from`/`to` ROIs) appear; the widget itself only
//! renders the rows it was given, so the row-building is GPU-free and unit-tested
//! via [`PlotWidget::feed_curves_roi_stats`]'s helper.
//!
//! [`CurvesROIWidget`]: https://www.silx.org/doc/silx/latest/modules/gui/plot/curvesroiwidget.html
//! [`curve_roi_counts`]: crate::widget::roi_stats::curve_roi_counts
//! [`PlotWidget::feed_curves_roi_stats`]: crate::widget::high_level::PlotWidget::feed_curves_roi_stats
//! [`PlotWidget::show_curves_roi_widget`]: crate::widget::high_level::PlotWidget::show_curves_roi_widget

use std::collections::HashMap;

use crate::widget::roi_stats::CurveRoiCounts;
use crate::widget::stats_widget::python_repr_float;

/// One curve ROI's row: a display label, its inclusive `x`-span (`from`, `to`),
/// and the raw/net counts and area reduced over the active curve inside it.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveRoiRow {
    /// Index of the ROI in the plot's ROI list.
    pub index: usize,
    /// Display label for the ROI (its name, or `ROI {index}` when unnamed).
    pub label: String,
    /// Lower edge of the ROI's `x`-span (silx `From`).
    pub from: f64,
    /// Upper edge of the ROI's `x`-span (silx `To`).
    pub to: f64,
    /// Raw/net counts and area of the active curve inside the ROI.
    pub counts: CurveRoiCounts,
}

/// silx `ROITable.INFO_NOT_FOUND`: shown for a value that cannot be computed.
pub const INFO_NOT_FOUND: &str = "????????";

/// A column of the table (silx `ROITable.COLUMNS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurvesRoiColumn {
    Id,
    Roi,
    Type,
    From,
    To,
    RawCounts,
    NetCounts,
    RawArea,
    NetArea,
}

impl CurvesRoiColumn {
    const ALL: [Self; 9] = [
        Self::Id,
        Self::Roi,
        Self::Type,
        Self::From,
        Self::To,
        Self::RawCounts,
        Self::NetCounts,
        Self::RawArea,
        Self::NetArea,
    ];

    /// Header tooltip (silx `ROITable.__setTooltip`; the area columns have none).
    pub(crate) fn tooltip(self) -> Option<&'static str> {
        Some(match self {
            Self::Roi => "Region of interest identifier",
            Self::Type => "Type of the ROI",
            Self::From => "X-value of the min point",
            Self::To => "X-value of the max point",
            Self::RawCounts => "Estimation of the integral between y=0 and the selected curve",
            Self::NetCounts => {
                "Estimation of the integral between the segment [maxPt, minPt] and the selected curve"
            }
            Self::Id | Self::RawArea | Self::NetArea => return None,
        })
    }

    fn title(self) -> &'static str {
        match self {
            Self::Id => "ID",
            Self::Roi => "ROI",
            Self::Type => "Type",
            Self::From => "From",
            Self::To => "To",
            Self::RawCounts => "Raw Counts",
            Self::NetCounts => "Net Counts",
            Self::RawArea => "Raw Area",
            Self::NetArea => "Net Area",
        }
    }
}

/// A user edit of a cell, to be applied by the plot that owns the ROIs
/// (silx `ROITable._itemChanged`). `index` is the plot's ROI list index.
#[derive(Clone, Debug, PartialEq)]
pub enum CurveRoiEdit {
    Name(usize, String),
    From(usize, f64),
    To(usize, f64),
}

/// A per-ROI curve-statistics table (silx `CurvesROIWidget`).
///
/// Holds the rows computed from the active curve + ROI list and renders them as
/// a grid: `ROI | From | To | Raw Counts | Net Counts | Raw Area | Net Area`.
/// Fill it via [`PlotWidget::feed_curves_roi_stats`] (or render+fill in one call
/// with [`PlotWidget::show_curves_roi_widget`]); [`Self::ui`] draws the current
/// rows.
///
/// [`PlotWidget::feed_curves_roi_stats`]: crate::widget::high_level::PlotWidget::feed_curves_roi_stats
/// [`PlotWidget::show_curves_roi_widget`]: crate::widget::high_level::PlotWidget::show_curves_roi_widget
#[derive(Default)]
pub struct CurvesRoiWidget {
    rows: Vec<CurveRoiRow>,
    /// The ROI (index in the plot's list) a click on its row selected.
    selected: Option<usize>,
    /// ROI type text per ROI index (silx `ROI.getType()`); absent shows `????????`.
    types: HashMap<usize, String>,
    /// No active curve: counts and areas cannot be computed (silx shows
    /// `????????` in them while keeping the ROI rows).
    curve_missing: bool,
    /// Draw the markers of every ROI, not only the selected one (silx
    /// "show all ROI markers" checkbox).
    show_all_markers: bool,
    /// Hidden column groups (silx `setCountsVisible(False)` /
    /// `setAreaVisible(False)`); both default to shown.
    counts_hidden: bool,
    area_hidden: bool,
    sort: Option<(CurvesRoiColumn, bool)>,
    /// Cell being edited: its row's ROI index and its column.
    editing: Option<(usize, CurvesRoiColumn)>,
    edits: Vec<CurveRoiEdit>,
}

/// silx `_FloatItem.__lt__`: empty and `????????` sort after every number.
fn float_cmp(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a, b) {
        (Some(a), Some(b)) => a.partial_cmp(&b).unwrap_or(Equal),
        (Some(_), None) => Less,
        (None, Some(_)) => Greater,
        (None, None) => Equal,
    }
}

/// silx protects the `ICR` and `DEFAULT` ROIs from name/range edits.
fn is_protected(name: &str) -> bool {
    matches!(name.to_uppercase().as_str(), "ICR" | "DEFAULT")
}

/// A button of the ROI window, to be applied by the plot that owns the ROIs
/// (silx `CurvesROIWidget` add / delete / reset / load / save buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurvesRoiAction {
    /// Add a ROI.
    Add,
    /// Delete the selected ROI (the plot's list index).
    Delete(usize),
    /// Remove all ROIs and add the default one.
    Reset,
    /// Load ROIs from an INI file. Absent on wasm32, which has no file dialog.
    #[cfg(not(target_arch = "wasm32"))]
    Load,
    /// Save the ROIs to an INI file. Absent on wasm32, which has no file dialog.
    #[cfg(not(target_arch = "wasm32"))]
    Save,
}

impl CurvesRoiWidget {
    /// Create an empty curve-ROI table.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current rows (one per curve ROI), as last filled.
    pub fn rows(&self) -> &[CurveRoiRow] {
        &self.rows
    }

    /// The ROI selected in the table, as an index in the plot's ROI list.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Select a ROI (silx `ROITable.setActiveRoi`), as an index in the plot's
    /// ROI list.
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
    }

    /// Whether every ROI's markers are drawn (silx `showAllMarkers`).
    pub fn show_all_markers(&self) -> bool {
        self.show_all_markers
    }

    /// Set whether every ROI's markers are drawn.
    pub fn set_show_all_markers(&mut self, show: bool) {
        self.show_all_markers = show;
    }

    /// Show or hide the `Raw Counts` / `Net Counts` columns (silx
    /// `setCountsVisible`).
    pub fn set_counts_visible(&mut self, visible: bool) {
        self.counts_hidden = !visible;
    }

    /// Show or hide the `Raw Area` / `Net Area` columns (silx
    /// `setAreaVisible`).
    pub fn set_area_visible(&mut self, visible: bool) {
        self.area_hidden = !visible;
    }

    /// The columns currently shown, in table order.
    pub fn visible_columns(&self) -> Vec<CurvesRoiColumn> {
        CurvesRoiColumn::ALL
            .into_iter()
            .filter(|c| match c {
                CurvesRoiColumn::Id => false,
                CurvesRoiColumn::RawCounts | CurvesRoiColumn::NetCounts => !self.counts_hidden,
                CurvesRoiColumn::RawArea | CurvesRoiColumn::NetArea => !self.area_hidden,
                _ => true,
            })
            .collect()
    }

    /// Set a ROI's type text (silx `ROI.setType`).
    pub fn set_roi_type(&mut self, index: usize, ty: Option<String>) {
        match ty {
            Some(ty) => self.types.insert(index, ty),
            None => self.types.remove(&index),
        };
    }

    /// Show the ROIs without a curve under them: counts and areas read
    /// `????????` (silx `computeRawAndNetCounts(None)`). `rows`' counts are
    /// ignored.
    pub fn set_rows_without_curve(&mut self, rows: Vec<CurveRoiRow>) {
        self.set_rows(rows);
        self.curve_missing = true;
    }

    /// Take the cell edits made since the last call, oldest first.
    pub fn drain_edits(&mut self) -> Vec<CurveRoiEdit> {
        std::mem::take(&mut self.edits)
    }

    /// Sort by `column` (silx header click): the first click ascends, a
    /// second on the same column descends.
    pub fn sort_by(&mut self, column: CurvesRoiColumn) {
        self.sort = match self.sort {
            Some((c, true)) if c == column => Some((column, false)),
            _ => Some((column, true)),
        };
    }

    /// The current sort column and direction (`true` = ascending).
    pub fn sort_state(&self) -> Option<(CurvesRoiColumn, bool)> {
        self.sort
    }

    fn number(&self, row: &CurveRoiRow, column: CurvesRoiColumn) -> Option<f64> {
        use CurvesRoiColumn as C;
        let counts = |v: f64| (!self.curve_missing).then_some(v);
        match column {
            C::From => Some(row.from),
            C::To => Some(row.to),
            C::RawCounts => counts(row.counts.raw_counts),
            C::NetCounts => counts(row.counts.net_counts),
            C::RawArea => counts(row.counts.raw_area),
            C::NetArea => counts(row.counts.net_area),
            _ => None,
        }
    }

    /// The text of one cell.
    pub fn cell_text(&self, row: &CurveRoiRow, column: CurvesRoiColumn) -> String {
        use CurvesRoiColumn as C;
        match column {
            C::Id => row.index.to_string(),
            C::Roi => row.label.clone(),
            C::Type => self
                .types
                .get(&row.index)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| INFO_NOT_FOUND.to_owned()),
            c => match self.number(row, c) {
                Some(v) => python_repr_float(v),
                None => INFO_NOT_FOUND.to_owned(),
            },
        }
    }

    /// Row positions (into [`Self::rows`]) in display order.
    pub fn display_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        if let Some((column, ascending)) = self.sort {
            order.sort_by(|&a, &b| {
                let (ra, rb) = (&self.rows[a], &self.rows[b]);
                let ord = match column {
                    CurvesRoiColumn::Id | CurvesRoiColumn::Roi | CurvesRoiColumn::Type => {
                        self.cell_text(ra, column).cmp(&self.cell_text(rb, column))
                    }
                    c => {
                        let (x, y) = (self.number(ra, c), self.number(rb, c));
                        // Missing values stay last in both directions.
                        if x.is_none() || y.is_none() {
                            return float_cmp(x, y);
                        }
                        float_cmp(x, y)
                    }
                };
                if ascending { ord } else { ord.reverse() }
            });
        }
        order
    }

    /// Whether a cell can be edited (silx `_getItem` flags).
    pub fn is_editable(&self, row: &CurveRoiRow, column: CurvesRoiColumn) -> bool {
        use CurvesRoiColumn as C;
        matches!(column, C::Roi | C::From | C::To) && !is_protected(&row.label)
    }

    /// Commit text typed into a cell (silx `_itemChanged`): an unparsable
    /// number reads as `0`, an unchanged value emits nothing.
    pub fn commit_edit(&mut self, index: usize, column: CurvesRoiColumn, text: &str) {
        use CurvesRoiColumn as C;
        let Some(row) = self.rows.iter().find(|r| r.index == index) else {
            return;
        };
        if !self.is_editable(row, column) {
            return;
        }
        let edit = match column {
            C::Roi => (row.label != text).then(|| CurveRoiEdit::Name(index, text.to_owned())),
            C::From | C::To => {
                if text.is_empty() || text == INFO_NOT_FOUND {
                    return;
                }
                let value = text.trim().parse::<f64>().unwrap_or(0.0);
                if column == C::From {
                    (value != row.from).then_some(CurveRoiEdit::From(index, value))
                } else {
                    (value != row.to).then_some(CurveRoiEdit::To(index, value))
                }
            }
            _ => None,
        };
        self.edits.extend(edit);
    }

    /// Replace the rows shown by the table (called by
    /// [`PlotWidget::feed_curves_roi_stats`]).
    ///
    /// [`PlotWidget::feed_curves_roi_stats`]: crate::widget::high_level::PlotWidget::feed_curves_roi_stats
    pub fn set_rows(&mut self, rows: Vec<CurveRoiRow>) {
        self.rows = rows;
        self.curve_missing = false;
        if !self.rows.iter().any(|r| Some(r.index) == self.selected) {
            self.selected = None;
        }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, row: &CurveRoiRow, column: CurvesRoiColumn) {
        let item = egui::Id::unique(("curves_roi_item", row.index, column as usize));
        let text = crate::widget::form::item_text(ui.ctx(), item, &self.cell_text(row, column));
        if self.editing == Some((row.index, column)) {
            // `QStyledItemDelegate`'s default editor under Fusion: a frameless,
            // left-aligned line edit (qitemeditorfactory.cpp:261-262,
            // qcommonstyle.cpp:5322-5323).
            let spec = crate::widget::form::LineEditSpec {
                size: Some(egui::vec2(
                    70.0,
                    crate::widget::form::body_line_edit_height(ui) - 2.0,
                )),
                align: egui::Align::LEFT,
                frame: false,
                left_inset: crate::widget::form::FRAMELESS_LINE_EDIT_TEXT_INSET,
                editable: true,
            };
            let id = egui::Id::unique(("curves_roi_edit", row.index, column as usize));
            let (response, committed) = crate::widget::form::item_text_editor(ui, id, &text, spec);
            if committed.is_some() || response.lost_focus() {
                self.editing = None;
            } else if !response.has_focus() {
                response.request_focus();
            }
            // Qt drops text equal to the item's (`QTableWidgetItem::setData`,
            // qtablewidget.cpp:1409): no `itemChanged` reaches silx. Other
            // text stays, as silx's `_updateRoiInfo` skips the ROI change
            // its own `_itemChanged` makes (CurvesROIWidget.py:676, 768).
            if let Some(typed) = committed.filter(|typed| *typed != text) {
                self.commit_edit(row.index, column, &typed);
                crate::widget::form::set_item_text(ui.ctx(), item, typed);
            }
            return;
        }
        if column == CurvesRoiColumn::Roi {
            let response = ui.selectable_label(self.selected == Some(row.index), &text);
            if response.clicked() {
                self.selected = Some(row.index);
            }
            if response.double_clicked() && self.is_editable(row, column) {
                self.editing = Some((row.index, column));
            }
            return;
        }
        let response = ui.add(egui::Label::new(&text).sense(egui::Sense::click()));
        if response.clicked() {
            self.selected = Some(row.index);
        }
        if response.double_clicked() && self.is_editable(row, column) {
            self.editing = Some((row.index, column));
        }
    }

    /// Render the curve-ROI table and its buttons. Columns: `ROI | From | To |
    /// Raw Counts | Net Counts | Raw Area | Net Area`; numeric cells use the
    /// shared `python_repr_float` formatting (CPython `repr(float)`).
    /// Returns the button clicked, if any.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<CurvesRoiAction> {
        ui.scope(|ui| {
            crate::widget::palette::qwidget_defaults(ui);
            self.table(ui)
        })
        .inner
    }

    fn table(&mut self, ui: &mut egui::Ui) -> Option<CurvesRoiAction> {
        ui.vertical_centered(|ui| ui.label(egui::RichText::new("ROIs").strong()));
        ui.checkbox(&mut self.show_all_markers, "show all ROI");
        let mut clicked_header = None;
        egui::Grid::new("curves_roi_grid")
            .striped(true)
            .show(ui, |ui| {
                for column in self.visible_columns() {
                    let arrow = match self.sort {
                        Some((c, asc)) if c == column => {
                            if asc {
                                " ▲"
                            } else {
                                " ▼"
                            }
                        }
                        _ => "",
                    };
                    let title = egui::RichText::new(format!("{}{arrow}", column.title())).strong();
                    let mut header = ui.add(egui::Label::new(title).sense(egui::Sense::click()));
                    if let Some(tip) = column.tooltip() {
                        header = header.on_hover_text(tip);
                    }
                    if header.clicked() {
                        clicked_header = Some(column);
                    }
                }
                ui.end_row();

                for pos in self.display_order() {
                    let row = self.rows[pos].clone();
                    for column in self.visible_columns() {
                        self.cell_ui(ui, &row, column);
                    }
                    ui.end_row();
                }
            });
        if let Some(column) = clicked_header {
            self.sort_by(column);
        }
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .button("Add ROI")
                .on_hover_text("Create a new ROI")
                .clicked()
            {
                action = Some(CurvesRoiAction::Add);
            }
            if ui
                .button("Delete ROI")
                .on_hover_text("Remove the selected ROI")
                .clicked()
                && let Some(index) = self.selected
            {
                action = Some(CurvesRoiAction::Delete(index));
            }
            if ui
                .button("Reset")
                .on_hover_text("Clear all created ROIs. We only let the default ROI")
                .clicked()
            {
                action = Some(CurvesRoiAction::Reset);
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                ui.separator();
                if ui
                    .button("Load")
                    .on_hover_text("Load ROIs from a .ini file")
                    .clicked()
                {
                    action = Some(CurvesRoiAction::Load);
                }
                if ui
                    .button("Save")
                    .on_hover_text("Save ROIs to a .ini file")
                    .clicked()
                {
                    action = Some(CurvesRoiAction::Save);
                }
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CurvesRoiColumn as C;

    fn row(index: usize, label: &str, from: f64, to: f64, raw: f64) -> CurveRoiRow {
        CurveRoiRow {
            index,
            label: label.into(),
            from,
            to,
            counts: CurveRoiCounts {
                raw_counts: raw,
                net_counts: raw,
                raw_area: raw,
                net_area: raw,
            },
        }
    }

    fn widget() -> CurvesRoiWidget {
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![
            row(0, "ICR", 0.0, 10.0, 5.0),
            row(1, "a", 1.0, 2.0, 30.0),
            row(2, "b", 3.0, 4.0, 10.0),
        ]);
        w
    }

    #[test]
    fn id_and_type_columns_show_index_and_unknown_type() {
        let mut w = widget();
        let r = w.rows()[1].clone();
        assert_eq!(w.cell_text(&r, C::Id), "1");
        assert_eq!(w.cell_text(&r, C::Type), "????????");
        w.set_roi_type(1, Some("energy".into()));
        assert_eq!(w.cell_text(&r, C::Type), "energy");
    }

    #[test]
    fn without_a_curve_counts_read_unknown_but_range_stays() {
        let mut w = widget();
        let rows = w.rows().to_vec();
        w.set_rows_without_curve(rows);
        let r = w.rows()[1].clone();
        assert_eq!(w.cell_text(&r, C::RawCounts), "????????");
        assert_eq!(w.cell_text(&r, C::NetArea), "????????");
        assert_ne!(w.cell_text(&r, C::From), "????????");
        let rows = w.rows().to_vec();
        w.set_rows(rows);
        assert_ne!(w.cell_text(&r, C::RawCounts), "????????");
    }

    #[test]
    fn edits_emit_only_changes_and_skip_protected_rois() {
        let mut w = widget();
        w.commit_edit(1, C::To, "2");
        assert!(w.drain_edits().is_empty(), "unchanged value");
        w.commit_edit(1, C::To, "7.5");
        w.commit_edit(1, C::From, "abc");
        w.commit_edit(1, C::Roi, "peak");
        w.commit_edit(1, C::From, "????????");
        w.commit_edit(0, C::To, "99");
        w.commit_edit(0, C::Roi, "x");
        assert_eq!(
            w.drain_edits(),
            vec![
                CurveRoiEdit::To(1, 7.5),
                CurveRoiEdit::From(1, 0.0),
                CurveRoiEdit::Name(1, "peak".into()),
            ]
        );
    }

    #[test]
    fn header_click_sorts_and_missing_values_stay_last() {
        let mut w = widget();
        w.sort_by(C::RawCounts);
        assert_eq!(w.display_order(), vec![0, 2, 1]);
        w.sort_by(C::RawCounts);
        assert_eq!(w.sort_state(), Some((C::RawCounts, false)));
        assert_eq!(w.display_order(), vec![1, 2, 0]);
        w.sort_by(C::Roi);
        assert_eq!(w.sort_state(), Some((C::Roi, true)));
        // Text sort: "ICR" < "a" < "b".
        assert_eq!(w.display_order(), vec![0, 1, 2]);
        let rows = w.rows().to_vec();
        w.set_rows_without_curve(rows);
        w.sort_by(C::RawCounts);
        assert_eq!(w.display_order(), vec![0, 1, 2], "all missing: stable");
    }

    #[test]
    fn counts_and_area_columns_can_be_hidden() {
        let mut w = CurvesRoiWidget::new();
        assert_eq!(w.visible_columns().len(), 8);
        w.set_counts_visible(false);
        assert!(!w.visible_columns().contains(&CurvesRoiColumn::NetCounts));
        assert!(w.visible_columns().contains(&CurvesRoiColumn::RawArea));
        w.set_area_visible(false);
        assert_eq!(w.visible_columns().len(), 4);
        w.set_counts_visible(true);
        w.set_area_visible(true);
        assert_eq!(w.visible_columns().len(), 8);
    }

    #[test]
    fn show_all_markers_toggles() {
        let mut w = CurvesRoiWidget::new();
        assert!(!w.show_all_markers());
        w.set_show_all_markers(true);
        assert!(w.show_all_markers());
    }

    /// silx `ROITable._updateRoiInfo` writes `str(float)`: the full value, so
    /// an edit does not round what it shows.
    #[test]
    fn numbers_read_as_python_str_of_the_float() {
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![row(1, "a", 1.2345, 7.0, 12.0625)]);
        let r = w.rows()[0].clone();
        assert_eq!(w.cell_text(&r, C::From), "1.2345");
        assert_eq!(w.cell_text(&r, C::To), "7.0");
        assert_eq!(w.cell_text(&r, C::RawCounts), "12.0625");
    }

    /// silx `ROITable.clear` hides the ID column; the checkbox reads
    /// "show all ROI" under a bold "ROIs" header.
    #[test]
    fn id_column_is_hidden_and_the_header_texts_match_silx() {
        use egui_kittest::kittest::Queryable;
        let mut w = widget();
        assert!(!w.visible_columns().contains(&C::Id));
        assert_eq!(w.visible_columns().len(), 8);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                let _ = w.ui(ui);
            });
        assert!(h.query_by_label("show all ROI").is_some());
        assert!(h.query_by_label("ROIs").is_some());
        assert!(h.query_by_label("ID").is_none());
    }

    /// silx's `ROITable` cells are `QTableWidgetItem`s edited by the default
    /// delegate: under Fusion a frameless line edit filled with Base, its text
    /// `horizontalMargin` 2 px in from the left.
    #[test]
    fn the_cell_editor_is_qt_s_frameless_delegate_line_edit() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut w = widget();
        w.editing = Some((1, C::From));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, w: &mut CurvesRoiWidget| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    let _ = w.ui(ui);
                },
                w,
            );
        h.run();
        let editor = h.get_by_role(Role::TextInput).rect();
        let mut text = None;
        let mut panels = Vec::new();
        for clipped in &h.output().shapes {
            match &clipped.shape {
                egui::Shape::Text(t) if t.galley.text() == "1.0" => text = Some(t.pos.x),
                egui::Shape::Rect(r) if r.rect == editor => {
                    panels.push((r.fill, r.stroke.width));
                }
                _ => {}
            }
        }
        assert_eq!(text, Some(editor.min.x + 2.0));
        assert_eq!(panels, [(egui::Color32::WHITE, 0.0)]);
    }

    /// An untouched editor leaves the item's text as it was, so silx's
    /// `_itemChanged` (CurvesROIWidget.py:663-697) never runs, even for a
    /// `nan` bound, which `value != roi.getFrom()` would count as changed.
    #[test]
    fn leaving_an_untouched_cell_editor_emits_no_edit() {
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![row(1, "a", f64::NAN, 2.0, 0.0)]);
        w.editing = Some((1, C::From));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, w: &mut CurvesRoiWidget| {
                    let _ = w.ui(ui);
                },
                w,
            );
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().editing.is_none(), "the editor closed");
        assert!(h.state_mut().drain_edits().is_empty());
    }

    /// A committed text is the item's own (`QTableWidgetItem::setData`): it
    /// stays when its value is unchanged and after the ROI change it makes,
    /// which silx's `_updateRoiInfo` skips (CurvesROIWidget.py:676, 768),
    /// the editor reopens on it, and the next other ROI value replaces it.
    #[test]
    fn a_committed_cell_text_stays_until_the_roi_changes_again() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        type Host = (CurvesRoiWidget, Vec<CurveRoiEdit>);
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![row(1, "a", 1.5, 4.0, 0.0)]);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (w, applied): &mut Host| {
                    // The host applies the last draw's edits before this one
                    // (`PlotWidget::apply_curves_roi_edits`).
                    let mut rows = w.rows().to_vec();
                    for edit in w.drain_edits() {
                        if let CurveRoiEdit::From(i, v) = edit {
                            rows.iter_mut()
                                .filter(|r| r.index == i)
                                .for_each(|r| r.from = v);
                        }
                        applied.push(edit);
                    }
                    w.set_rows(rows);
                    let _ = w.ui(ui);
                },
                (w, Vec::new()),
            );
        let open = |h: &mut egui_kittest::Harness<'_, Host>| {
            h.state_mut().0.editing = Some((1, C::From));
            h.run();
        };
        let commit = |h: &mut egui_kittest::Harness<'_, Host>, text: &str| {
            open(h);
            type_into(h, 0, text);
            h.key_press(egui::Key::Enter);
            h.run();
            std::mem::take(&mut h.state_mut().1)
        };

        assert!(commit(&mut h, "1.50").is_empty(), "1.5 is unchanged");
        assert!(h.query_by_label("1.50").is_some());

        assert_eq!(commit(&mut h, "2.00"), [CurveRoiEdit::From(1, 2.0)]);
        assert!(h.query_by_label("2.00").is_some(), "its own change");

        open(&mut h);
        h.run();
        assert_eq!(shown(&h, 0), "2.00", "setEditorData reads the item");
        h.key_press(egui::Key::Escape);
        h.run();

        h.state_mut().0.set_rows(vec![row(1, "a", 3.0, 4.0, 0.0)]);
        h.run();
        assert!(h.query_by_label("3.0").is_some());
        assert!(h.query_by_label("2.00").is_none());
    }

    /// silx's `_updateRoiInfo` `setText`s the open editor's item, whose
    /// `dataChanged` gives the editor the new text (`setEditorData`,
    /// qabstractitemview.cpp:3417-3431): typed text and its undo history go,
    /// the caret at the end (qwidgetlinecontrol.cpp:734-752).
    #[test]
    fn an_open_editor_takes_its_roi_change() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![row(1, "a", 1.5, 4.0, 0.0)]);
        w.editing = Some((1, C::From));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, w: &mut CurvesRoiWidget| {
                    let _ = w.ui(ui);
                },
                w,
            );
        h.run();
        type_into(&mut h, 0, "9");
        assert_eq!(shown(&h, 0), "9");

        h.state_mut().set_rows(vec![row(1, "a", 3.0, 4.0, 0.0)]);
        h.run();
        assert_eq!(shown(&h, 0), "3.0");
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run();
        assert_eq!(shown(&h, 0), "3.0", "setText clears the history");
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .expect("editor")
            .type_text("5");
        h.run();
        assert_eq!(shown(&h, 0), "3.05");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state_mut().drain_edits(), [CurveRoiEdit::From(1, 3.05)]);
    }

    /// The widget's labels are `QLabel`s, which select no text, and the host's
    /// label after it keeps the host's selection.
    #[test]
    fn the_labels_are_unselectable_and_the_host_keeps_its_own() {
        use egui_kittest::kittest::Queryable;
        let mut w = CurvesRoiWidget::new();
        w.set_rows(vec![row(1, "a", 1.0, 2.0, 0.0)]);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, w: &mut CurvesRoiWidget| {
                    let _ = w.ui(ui);
                    ui.label("host");
                },
                w,
            );
        h.run();
        let mut cursor_over = |label: &str| {
            let at = h.get_by_label(label).rect().center();
            h.hover_at(at);
            h.run();
            h.output().platform_output.cursor_icon
        };
        assert_eq!(cursor_over("ROIs"), egui::CursorIcon::Default);
        assert_eq!(cursor_over("host"), egui::CursorIcon::Text);
    }

    #[test]
    fn header_tooltips_follow_silx() {
        assert_eq!(C::Roi.tooltip(), Some("Region of interest identifier"));
        assert_eq!(C::Type.tooltip(), Some("Type of the ROI"));
        assert_eq!(C::From.tooltip(), Some("X-value of the min point"));
        assert_eq!(C::To.tooltip(), Some("X-value of the max point"));
        assert!(C::RawCounts.tooltip().unwrap().contains("between y=0"));
        assert!(C::NetCounts.tooltip().unwrap().contains("[maxPt, minPt]"));
        assert_eq!(C::RawArea.tooltip(), None);
    }
}
