//! ROI manager: a detached window that edits the plot's regions of interest —
//! each ROI's color, name, current/highlighted state, line width/style, and
//! fill — directly on the plot's single ROI collection, mirroring silx
//! `RegionOfInterestManager` / `RegionOfInterestTableWidget` (`tools/roi.py`).
//!
//! The ROIs themselves (geometry + appearance, [`ManagedRoi`]) live on the
//! [`Plot`](crate::core::plot::Plot) as the single source of truth and are
//! rendered by the live plot, so edits here appear on the plot immediately.
//! This widget owns no ROI state — only its window's open/position — so there
//! is one ROI collection, not two.

use crate::core::roi::{ArcGeometry, Roi, RoiInteractionMode};
use crate::widget::qt_font_metrics::{self, font_metrics};
use crate::widget::{form, icons};
// `ManagedRoi`/`RoiLineStyle` live in `core::roi` (the geometry's home) so
// `Plot::rois` can own them; re-exported here to keep the
// `widget::roi_manager::{ManagedRoi, RoiLineStyle}` import path valid.
pub use crate::core::roi::{ManagedRoi, RoiLineStyle};
use crate::widget::high_level::{Plot2D, PlotWidget};
use crate::widget::interaction::RoiDrawKind;
use crate::widget::plot_widget::PlotInteractionMode;

/// A detached window that edits the plot's ROIs (silx `RegionOfInterestManager`
/// table). Stateless beyond its window: every control mutates the plot's single
/// [`ManagedRoi`] collection, so changes render on the plot at once.
pub struct RoiManagerWidget {
    win: crate::widget::detached::DetachedWindow,
    /// Whether the detached manager window is shown.
    pub open: bool,
    /// silx `CreateRoiModeAction.setSingleShot` for every creation action.
    single_shot: bool,
    /// `PlotResponse::roi_created` of the last plot frame, consumed by the next
    /// [`Self::ui`] to stop a single-shot creation.
    roi_created: bool,
    /// Whether the panel ends with an rsplot-only "Clear all" button; silx's
    /// dock has none.
    clear_all: bool,
}

/// The ROI kinds the manager offers creation actions for, in silx
/// `RegionOfInterestManager.ROI_CLASSES` order.
pub const CREATE_ROI_KINDS: [RoiDrawKind; 12] = [
    RoiDrawKind::Point,
    RoiDrawKind::Cross,
    RoiDrawKind::Rect,
    RoiDrawKind::Circle,
    RoiDrawKind::Ellipse,
    RoiDrawKind::Polygon,
    RoiDrawKind::Line,
    RoiDrawKind::HLine,
    RoiDrawKind::VLine,
    RoiDrawKind::Arc,
    RoiDrawKind::VRange,
    RoiDrawKind::Band,
];

/// Icon size of the creation `QToolBar` (`setIconSize(QSize(16, 16))`).
const TOOLBAR_ICON_PX: f32 = icons::FRAMED_ICON_PX;
/// `QToolBarLayout` margins: Fusion `PM_ToolBarItemMargin` plus
/// `PM_ToolBarFrameWidth`.
const TOOLBAR_MARGIN: i8 = 2 + 2;
/// Fusion `PM_ToolBarItemSpacing`.
const TOOLBAR_SPACING: f32 = 1.0;
/// Fusion `PM_ToolBarHandleExtent`, which `QToolBarLayout` also takes as the
/// least height of the toolbar's line of items.
const TOOLBAR_HANDLE_EXTENT: f32 = 9.0;
/// Fusion `PM_LayoutLeftMargin` (and top, right, bottom) of a child widget's
/// layout: the dock content's `QVBoxLayout` margins.
const LAYOUT_MARGIN: i8 = 9;
/// Fusion `PM_LayoutVerticalSpacing`: the gap the dock content's
/// `QVBoxLayout` leaves between its items.
const LAYOUT_SPACING: f32 = 6.0;

impl Default for RoiManagerWidget {
    fn default() -> Self {
        Self {
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::new("roi_manager_widget"),
                egui::vec2(320.0, 360.0),
            ),
            open: false,
            single_shot: false,
            roi_created: false,
            clear_all: false,
        }
    }
}

impl RoiManagerWidget {
    /// Create a new ROI Manager Widget.
    pub fn new() -> Self {
        Self::default()
    }

    /// silx `setSingleShot` on every creation action: creation stops after the
    /// first ROI is finalized.
    #[must_use]
    pub fn with_single_shot(mut self, single_shot: bool) -> Self {
        self.single_shot = single_shot;
        self
    }

    /// Show an rsplot-only "Clear all" button under the table (off by default,
    /// as silx's dock has none); it calls `clear_rois`.
    #[must_use]
    pub fn with_clear_all(mut self, clear_all: bool) -> Self {
        self.clear_all = clear_all;
        self
    }

    /// Report the frame's `PlotResponse::roi_created` (call once per plot
    /// frame, before [`Self::ui`]); a single-shot action stops on it.
    pub fn set_roi_created(&mut self, created: Option<usize>) {
        self.roi_created |= created.is_some();
    }

    /// The creation actions in silx order, carrying this manager's single-shot.
    pub fn create_actions(&self) -> Vec<CreateRoiModeAction> {
        CREATE_ROI_KINDS
            .iter()
            .map(|&k| CreateRoiModeAction::new(k).with_single_shot(self.single_shot))
            .collect()
    }

    /// The dock content's `QWidget::sizeHint`, at which a dock opens: the
    /// hints of [`Self::panel`]'s items (creation toolbar, the mode-selector
    /// toolbar while it is empty, the table) stacked `LAYOUT_SPACING` apart,
    /// as wide as the widest, inside `LAYOUT_MARGIN`.
    pub fn size_hint(&self) -> egui::Vec2 {
        let items = [
            tool_bar_hint(&vec![
                icons::tool_button_size(TOOLBAR_ICON_PX);
                self.create_actions().len()
            ]),
            tool_bar_hint(&[]),
            RegionOfInterestTableWidget::SIZE_HINT,
        ];
        let width = items.iter().map(|item| item.x).fold(0.0, f32::max);
        let height = items.iter().map(|item| item.y).sum::<f32>()
            + LAYOUT_SPACING * (items.len() - 1) as f32;
        egui::vec2(width, height) + egui::Vec2::splat(2.0 * f32::from(LAYOUT_MARGIN))
    }

    /// silx toolbar: one checkable "Add <ROI>" action per kind, then the
    /// interaction-mode selector of the current ROI, each a [`layout_item`]
    /// in the host's `spacing`.
    fn creation_toolbar(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget, spacing: egui::Vec2) {
        let roi_created = std::mem::take(&mut self.roi_created);
        layout_item(ui, spacing, |ui| {
            tool_bar(ui, |ui| {
                for action in self.create_actions() {
                    action.ui(ui, plot, roi_created);
                }
            })
        });
        // The mode-selector toolbar (`AutoHideToolBar`) stays laid out even
        // while it has nothing to show.
        layout_item(ui, spacing, |ui| {
            tool_bar(ui, |ui| RoiModeSelectorAction::ui(ui, plot))
        });
    }

    /// Show the ROI Manager floating window: a row per plot ROI (current-ROI
    /// radio, color swatch, name field, line width/style, fill toggle, remove
    /// button), the silx creation actions and mode selector, and a
    /// clear-all button (silx `RegionOfInterestTableWidget` /
    /// `RegionOfInterestManager`). Every control edits `plot`'s ROIs directly.
    pub fn show(&mut self, ctx: &egui::Context, plot: &mut Plot2D) {
        if !self.open {
            return;
        }
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let signals =
            crate::widget::detached::show_detached(ctx, id, "ROI Manager", size, pos, |ui| {
                self.ui(ui, plot);
            });
        self.win.apply_signals(&signals, &mut self.open);
    }

    /// Render the manager controls into `ui`, editing `plot`'s ROIs: the
    /// [`RegionOfInterestTableWidget`] rows, each followed by an "Appearance"
    /// cell with the colour, line and fill controls.
    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut Plot2D) {
        self.panel(ui, plot, true);
    }

    /// The one layout of silx's ROI dock, shared by [`Self::ui`] and
    /// `PlotWidget::show_roi_manager`: creation toolbar, mode selector, table
    /// (with the "Appearance" column when `appearance`), then "Clear all" when [`Self::with_clear_all`].
    pub fn panel(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget, appearance: bool) {
        // The dock's content `QWidget` lays its rows out in a `QVBoxLayout`.
        qt_font_metrics::whole_ppem(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(LAYOUT_MARGIN)
                .show(ui, |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    let spacing = ui.spacing().item_spacing;
                    ui.spacing_mut().item_spacing.y = LAYOUT_SPACING;
                    self.creation_toolbar(ui, plot, spacing);
                    // The plot owns the fallback colour; read it before the row loop.
                    let default_color = plot.plot().roi_color;
                    let header = appearance.then_some("Appearance");
                    // "Clear all" is pinned under the table, which takes the rest.
                    let below = if plot.rois().is_empty() || !self.clear_all {
                        0.0
                    } else {
                        ui.spacing().interact_size.y + LAYOUT_SPACING
                    };
                    layout_item(ui, spacing, |ui| {
                        RegionOfInterestTableWidget::ui_with(
                            ui,
                            plot,
                            header,
                            below,
                            |ui, i, r| {
                                // Per-ROI color (defaults to the plot's ROI color).
                                let mut color = r.color.unwrap_or(default_color);
                                if ui.color_edit_button_srgba(&mut color).changed() {
                                    r.color = Some(color);
                                }
                                // Line width (silx setLineWidth), edited as
                                // silx's profile ROI editor edits its own: a
                                // `W:` label and a spin box (editors.py:62-74),
                                // here a `QDoubleSpinBox` of Qt's 2 decimals
                                // and single step 1.
                                let caption = icons::qt_tool_tip(ui.label("W:"), "Line width");
                                form::spin_box_by(
                                    ui,
                                    &mut r.line_width,
                                    &form::SpinSpec {
                                        range: 0.1..=20.0,
                                        decimals: Some(2),
                                        step: |v: f32, up| if up { v + 1.0 } else { v - 1.0 },
                                        caption: caption.id,
                                        tooltip: "",
                                        up_label: "Increase value",
                                        down_label: "Decrease value",
                                    },
                                );
                                // Line style (silx setLineStyle).
                                icons::fusion_combo(
                                    ui,
                                    ("roi_line_style", i),
                                    None,
                                    None,
                                    r.line_style.label(),
                                    |ui| {
                                        for s in [
                                            RoiLineStyle::Solid,
                                            RoiLineStyle::Dashed,
                                            RoiLineStyle::Dotted,
                                        ] {
                                            ui.selectable_value(&mut r.line_style, s, s.label());
                                        }
                                    },
                                );
                                // Gap color for dashed/dotted outlines (silx setLineGapColor): a
                                // checkbox enables it, then a swatch edits it. Only affects
                                // non-solid line styles.
                                let mut has_gap = r.gap_color.is_some();
                                if ui
                                    .checkbox(&mut has_gap, "gap")
                                    .on_hover_text("Fill dash/dot gaps with a color")
                                    .changed()
                                {
                                    r.gap_color = has_gap.then_some(default_color);
                                }
                                if let Some(mut gap) = r.gap_color
                                    && ui.color_edit_button_srgba(&mut gap).changed()
                                {
                                    r.gap_color = Some(gap);
                                }
                                // Fill toggle (silx setFill).
                                ui.checkbox(&mut r.fill, "fill")
                                    .on_hover_text("Fill interior");
                            },
                        );
                    });

                    if self.clear_all
                        && !plot.rois().is_empty()
                        && layout_item(ui, spacing, |ui| ui.button("Clear all")).clicked()
                    {
                        plot.clear_rois();
                    }
                });
        });
    }
}

/// One item of the dock content's `QVBoxLayout`, which `panel` stacks
/// `LAYOUT_SPACING` apart: `add` lays it out in the host's `spacing`.
fn layout_item<R>(
    ui: &mut egui::Ui,
    spacing: egui::Vec2,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = spacing;
        add(ui)
    })
    .inner
}

/// A `QToolBar`: `add` lays its items out in one row, `TOOLBAR_SPACING`
/// apart, inside `TOOLBAR_MARGIN`, so the bar is its tallest item (at least
/// `TOOLBAR_HANDLE_EXTENT`) plus the margins.
fn tool_bar<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .inner_margin(TOOLBAR_MARGIN)
        .show(ui, |ui| {
            // The line starts `TOOLBAR_HANDLE_EXTENT` tall (not
            // `ui.horizontal`'s `interact_size.y`) and grows to its tallest
            // item.
            let line = egui::vec2(ui.available_width(), TOOLBAR_HANDLE_EXTENT);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(line, layout, |ui| {
                ui.spacing_mut().item_spacing.x = TOOLBAR_SPACING;
                ui.set_min_height(TOOLBAR_HANDLE_EXTENT);
                add(ui)
            })
            .inner
        })
        .inner
}

/// `QToolBarLayout::sizeHint` of a [`tool_bar`] holding items of these
/// hints: their widths `TOOLBAR_SPACING` apart by the tallest (at least
/// `TOOLBAR_HANDLE_EXTENT`), inside `TOOLBAR_MARGIN`.
fn tool_bar_hint(items: &[egui::Vec2]) -> egui::Vec2 {
    let width = items.iter().map(|item| item.x).sum::<f32>()
        + TOOLBAR_SPACING * items.len().saturating_sub(1) as f32;
    let height = items
        .iter()
        .map(|item| item.y)
        .fold(TOOLBAR_HANDLE_EXTENT, f32::max);
    egui::vec2(width, height) + egui::Vec2::splat(2.0 * f32::from(TOOLBAR_MARGIN))
}

/// One row of the ROI table, as silx `RegionOfInterestTableWidget._sync` fills
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct RoiTableRow {
    /// Label column check state (`isVisible`).
    pub visible: bool,
    /// Label column text (`getName`).
    pub name: String,
    /// Edit column check state (`isEditable`).
    pub editable: bool,
    /// Kind column: the ROI class `SHORT_NAME`, capitalized.
    pub kind: String,
    /// Coordinates column: the readable `str(roi)` parameters.
    pub coordinates: String,
}

/// A user edit in the ROI table, applied through the plot's owner APIs.
#[derive(Clone, Debug, PartialEq)]
pub enum RoiTableEdit {
    /// The Label cell changed: silx sets both `setVisible` and `setName`.
    Label {
        index: usize,
        visible: bool,
        name: String,
    },
    /// The Edit cell was toggled (`setEditable`).
    Editable { index: usize, editable: bool },
    /// The delete button (`removeRoi`).
    Delete { index: usize },
    /// A row was clicked: make its ROI current (`setCurrentRoi`).
    MakeCurrent { index: usize },
    /// The current row was clicked again: no ROI is current.
    ClearCurrent,
}

impl RoiTableEdit {
    /// Apply the edit to `plot`.
    pub fn apply(self, plot: &mut PlotWidget) {
        match self {
            RoiTableEdit::Label {
                index,
                visible,
                name,
            } => {
                plot.set_roi_visible(index, visible);
                plot.set_roi_name(index, name);
            }
            RoiTableEdit::Editable { index, editable } => {
                if let Some(r) = plot.rois_mut().get_mut(index) {
                    r.editable = editable;
                }
            }
            RoiTableEdit::Delete { index } => plot.remove_roi(index),
            RoiTableEdit::MakeCurrent { index } => plot.set_current_roi(Some(index)),
            RoiTableEdit::ClearCurrent => plot.set_current_roi(None),
        }
    }
}

/// The colour of a Qt `QTableView`'s grid (`showGrid`) over the window colour
/// `window`, measured on silx's ROI table across window colours: `darker(120)`.
fn grid_color(window: egui::Color32) -> egui::Color32 {
    icons::scaled(window, 100, 120)
}

/// The colour of the `QTableView`'s frame over `window`, measured likewise:
/// Fusion's outline (`darker(140)`) `lighter(108)`.
fn frame_color(window: egui::Color32) -> egui::Color32 {
    icons::scaled(window, 108, 140)
}
/// Fusion `PM_DefaultFrameWidth` of the `QTableView` frame.
const FRAME_WIDTH: f32 = 1.0;
/// The cosmetic pen `QTableView` draws its grid with.
const GRID_LINE_WIDTH: f32 = 1.0;
/// Fusion `PM_HeaderMargin`, above and below a header section's text.
const HEADER_MARGIN: f32 = 2.0;
/// `PM_HeaderDefaultSectionSizeVertical`: a row's section, its cell and the
/// grid line on its last pixel, unless the font needs more ([`row_section`]).
const ROW_SECTION: f32 = 30.0;
/// The margins of the `QHBoxLayout` in silx's delete cell widget.
const DELETE_CELL_MARGIN: f32 = 2.0;

/// `QHeaderView::minimumSectionSize` under Fusion (`qheaderview.cpp:1632`):
/// the font's `maxWidth` across a horizontal section, its height down a
/// vertical one, between two `PM_HeaderMargin`s.
fn minimum_section(ui: &egui::Ui, horizontal: bool) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let size = if horizontal {
        qt_font_metrics::max_width(ui.ctx(), &font)
    } else {
        qt_font_metrics::height(ui.ctx(), &font)
    };
    size + 2.0 * HEADER_MARGIN
}

/// A row's section: `QHeaderViewPrivate::updateDefaultSectionSizeFromStyle`
/// (`qheaderview.cpp:4037`) makes the vertical default at least the vertical
/// `minimumSectionSize`.
fn row_section(ui: &egui::Ui) -> f32 {
    minimum_section(ui, false).max(ROW_SECTION)
}

/// One table cell `width` wide: Qt's cell rect, its section less the grid
/// line on the section's last pixel, which the Grid's spacing leaves.
fn row_cell<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let size = egui::vec2(width, row_section(ui) - GRID_LINE_WIDTH);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            add(ui)
        },
    )
    .inner
}

/// Fusion's `PM_IndicatorWidth` and `PM_IndicatorHeight`.
const CHECK_INDICATOR: f32 = 14.0;
/// Qt's item view text margin, `PM_FocusFrameHMargin + 1`.
const ITEM_TEXT_MARGIN: f32 = 3.0;

/// The column Qt's item view gives a cell's check indicator: the indicator
/// between two text margins, the text's display rect starting after it.
const CHECK_COLUMN: f32 = CHECK_INDICATOR + 2.0 * ITEM_TEXT_MARGIN;

/// Where Qt's item view puts the check indicator of the cell `cell`: centred
/// in the cell's check column, rounding down.
fn check_indicator_rect(cell: egui::Rect) -> egui::Rect {
    let free = egui::vec2(CHECK_COLUMN, cell.height()) - egui::Vec2::splat(CHECK_INDICATOR);
    egui::Rect::from_min_size(
        cell.min + (free / 2.0).floor(),
        egui::Vec2::splat(CHECK_INDICATOR),
    )
}

/// Where silx's delete cell widget puts its button in the cell `cell`: the
/// widget fills the cell, and its `QHBoxLayout` centres the button between
/// two stretches, the first taking the odd pixel, while `QWidgetItem` centres
/// it vertically rounding down.
fn delete_button_rect(cell: egui::Rect) -> egui::Rect {
    let button = icons::tool_button_size(icons::FRAMED_ICON_PX);
    let free = cell.size() - egui::Vec2::splat(2.0 * DELETE_CELL_MARGIN) - button;
    let offset = egui::vec2((free.x / 2.0).round(), (free.y / 2.0).floor());
    egui::Rect::from_min_size(
        cell.min + egui::Vec2::splat(DELETE_CELL_MARGIN) + offset,
        button,
    )
}

/// A header section's text in a cell `width` wide, as Qt's `QHeaderView`
/// draws it. The section is the font height between two `HEADER_MARGIN`s,
/// its last pixel the header's bottom line; the text starts a
/// `HEADER_MARGIN` into the section, its baseline the font ascent below the
/// top margin, clipped without an ellipsis to `SE_HeaderLabel`, the section
/// less a `HEADER_MARGIN` on every side.
fn header_cell(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    let color = ui.visuals().text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (ascent, _) = font_metrics(ui.ctx(), &font);
    let height =
        HEADER_MARGIN + qt_font_metrics::height(ui.ctx(), &font) + HEADER_MARGIN - GRID_LINE_WIDTH;
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), text));
    let section = egui::Rect::from_min_max(rect.min, rect.max + egui::Vec2::splat(GRID_LINE_WIDTH));
    let top = rect.min.y + HEADER_MARGIN + ascent - galley_baseline(&galley, ascent);
    ui.painter()
        .with_clip_rect(section.shrink(HEADER_MARGIN))
        .galley(egui::pos2(rect.min.x + HEADER_MARGIN, top), galley, color);
    response
}

/// The offset of `galley`'s first baseline below its top, `fallback` when it
/// has no glyph.
fn galley_baseline(galley: &egui::Galley, fallback: f32) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
        .unwrap_or(fallback)
}

/// Qt's item view text in a cell's display rect `display`, as
/// `QCommonStyle` draws it: one line an `ITEM_TEXT_MARGIN` in from either
/// side, word-wrapped as QTableView's wordWrap does and ended with "…" when
/// more follows, centred vertically as a `QFontMetrics` height
/// line with its baseline the font ascent below the line's top. `selected`
/// fills the rect with the selection colour.
fn item_text(
    ui: &mut egui::Ui,
    display: egui::Rect,
    text: &str,
    sense: egui::Sense,
    selected: bool,
) -> egui::Response {
    let visuals = ui.visuals();
    let color = if selected {
        visuals.selection.stroke.color
    } else {
        visuals.text_color()
    };
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font_id.clone(), color);
    job.wrap = egui::text::TextWrapping {
        max_width: display.width() - 2.0 * ITEM_TEXT_MARGIN,
        max_rows: 1,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let response = ui.allocate_rect(display, sense);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), galley.text())
    });
    if selected {
        ui.painter()
            .rect_filled(display, 0.0, ui.visuals().selection.bg_fill);
    }
    // `calculateElidedText` places the line with `QStyle::alignedRect`
    // (qcommonstyle.cpp:871-872).
    let (ascent, _) = font_metrics(ui.ctx(), &font_id);
    let line = qt_font_metrics::height(ui.ctx(), &font_id);
    let top = display.min.y + qt_font_metrics::aligned_rect_offset(display.height(), line) + ascent
        - galley_baseline(&galley, ascent);
    ui.painter().galley(
        egui::pos2(display.min.x + ITEM_TEXT_MARGIN, top),
        galley,
        color,
    );
    response
}

/// silx's Label column item in the cell `cell`: its visibility check, then
/// the name as plain text, turned into its delegate's editor by a
/// double-click, which Enter and losing focus commit and Escape reverts.
/// Returns whether `visible` or `name` changed.
fn roi_label_cell(
    ui: &mut egui::Ui,
    cell: egui::Rect,
    index: usize,
    visible: &mut bool,
    name: &mut String,
) -> bool {
    let checked = table_checkbox(ui, visible, check_indicator_rect(cell)).changed();
    let display = cell.with_min_x(cell.min.x + CHECK_COLUMN);
    let id = egui::Id::new(("roi_name_edit", index));
    if ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
        // `QStyledItemDelegate`'s default editor, a frameless left-aligned
        // line edit on the item's text rect.
        let spec = form::LineEditSpec {
            size: Some(display.size()),
            align: egui::Align::LEFT,
            frame: false,
            left_inset: form::FRAMELESS_LINE_EDIT_TEXT_INSET,
            editable: true,
        };
        let (edit, committed) = ui
            .scope_builder(egui::UiBuilder::new().max_rect(display), |ui| {
                form::item_text_editor(ui, id.with("editor"), name, spec)
            })
            .inner;
        if committed.is_some() || edit.lost_focus() {
            ui.data_mut(|d| d.insert_temp(id, false));
        } else if !edit.has_focus() {
            edit.request_focus();
        }
        // `QTableWidgetItem::setData` drops an equal text, so silx's
        // `__itemChanged` does not run (qtablewidget.cpp:1403-1411).
        let renamed = committed.filter(|text| text != name);
        if let Some(text) = &renamed {
            name.clone_from(text);
        }
        checked || renamed.is_some()
    } else {
        let label = item_text(ui, display, name, egui::Sense::click(), false);
        if label.double_clicked() {
            ui.data_mut(|d| d.insert_temp(id, true));
        }
        checked
    }
}

/// A Fusion check indicator as the ROI table shows it at `indicator`
/// (`PE_IndicatorItemViewItemCheck`: an
/// [`icons::fusion_check_indicator`](crate::widget::icons::fusion_check_indicator)
/// that a view never sinks, its focus cleared at qcommonstyle.cpp:2279), which
/// only a click on the box toggles.
fn table_checkbox(ui: &mut egui::Ui, value: &mut bool, indicator: egui::Rect) -> egui::Response {
    let mut response = ui.allocate_rect(indicator, egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, "")
    });
    crate::widget::icons::fusion_check_indicator(ui, indicator, *value, false, false);
    response
}

/// silx `RegionOfInterestTableWidget`: Label (visibility check and name), Edit,
/// Kind, Coordinates and a delete column, one row per ROI of the plot.
pub struct RegionOfInterestTableWidget;

impl RegionOfInterestTableWidget {
    /// The column headers (`RegionOfInterestTableWidget.__init__`).
    pub const HEADERS: [&'static str; 5] = ["Label", "Edit", "Kind", "Coordinates", ""];

    /// `PM_HeaderDefaultSectionSizeHorizontal`: silx's `Interactive` Label
    /// section.
    const LABEL_SECTION: f32 = 100.0;
    /// `QAbstractScrollArea::sizeHint` under its default `AdjustIgnored`
    /// size-adjust policy.
    const SIZE_HINT: egui::Vec2 = egui::vec2(256.0, 192.0);

    /// The cell width of each of [`Self::HEADERS`]' sections in a viewport
    /// `width` wide, as silx's header sizes them: Label fixed, Edit, Kind and
    /// delete (`ResizeToContents`) the widest of their header's and items'
    /// size hints, the items' with the grid line, and the header's
    /// `minimumSectionSize`, and Coordinates (`Stretch`) what is left, so the
    /// cells elide to the viewport instead of widening it. A cell is its
    /// section less the grid line.
    fn section_widths(
        ui: &egui::Ui,
        rows: &[RoiTableRow],
        width: f32,
        has_extra: bool,
    ) -> [f32; 5] {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let text_width = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
                .ceil()
        };
        // `ResizeToContents`: the header's hint, the items' (`sizeHintForColumn`
        // with the grid line) and `minimumSectionSize`, whichever is widest.
        let minimum = minimum_section(ui, true);
        let resize_to_contents = |column: usize, items: f32| {
            (text_width(Self::HEADERS[column]) + 2.0 * HEADER_MARGIN)
                .max(items + GRID_LINE_WIDTH)
                .max(minimum)
        };
        let kind = resize_to_contents(
            2,
            rows.iter()
                .map(|r| text_width(&r.kind) + 2.0 * ITEM_TEXT_MARGIN)
                .fold(0.0, f32::max),
        );
        let edit = resize_to_contents(1, CHECK_COLUMN);
        // silx's delete cell widget: the button inside its layout's margins.
        let delete = resize_to_contents(
            4,
            icons::tool_button_size(icons::FRAMED_ICON_PX).x + 2.0 * DELETE_CELL_MARGIN,
        );
        let extra = if has_extra { 160.0 } else { 0.0 };
        let coordinates = width - Self::LABEL_SECTION - edit - kind - delete - extra;
        let cell = |section: f32| section - GRID_LINE_WIDTH;
        [
            cell(Self::LABEL_SECTION),
            cell(edit),
            cell(kind),
            cell(coordinates).max(40.0),
            cell(delete),
        ]
    }

    /// The table content for `plot`'s ROIs.
    pub fn rows(plot: &PlotWidget) -> Vec<RoiTableRow> {
        plot.rois()
            .iter()
            .map(|m| {
                let kind = roi_kind(&m.roi);
                let mut chars = kind.chars();
                let kind = chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect())
                    .unwrap_or_default();
                RoiTableRow {
                    visible: m.visible,
                    name: m.name.clone(),
                    editable: m.editable,
                    kind,
                    coordinates: roi_description(&m.roi),
                }
            })
            .collect()
    }

    /// Draw the table and apply the user's edits to `plot`. Clicking the
    /// coordinates makes the row's ROI current (highlighted while it is);
    /// clicking the current one again clears the selection.
    pub fn ui(ui: &mut egui::Ui, plot: &mut PlotWidget) {
        Self::ui_with(ui, plot, None, 0.0, |_, _, _| {});
    }

    /// [`Self::ui`] with one extra column after the delete button, titled
    /// `extra_header`, whose cell `extra` fills for each ROI (given its index).
    /// Like silx's `QTableView` the framed viewport takes the height the host
    /// has, less `below` for what the caller draws underneath (200 px when the
    /// host's height is unbounded).
    pub fn ui_with(
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        extra_header: Option<&str>,
        below: f32,
        mut extra: impl FnMut(&mut egui::Ui, usize, &mut ManagedRoi),
    ) {
        qt_font_metrics::whole_ppem(ui, |ui| {
            let rows = Self::rows(plot);
            let current = plot.current_roi();
            let mut edits = Vec::new();
            // Cell origins per column, the last column's section end and section
            // ends per row, to draw the grid once the Grid has laid its cells out.
            let (mut column_x, mut row_end) = (Vec::new(), Vec::new());
            let mut sections_end = 0.0;
            let mut header_bottom = 0.0;
            let background = ui.painter().add(egui::Shape::Noop);
            let available = ui.available_height();
            let table_height = if available.is_finite() && available < 1.0e6 {
                (available - below).max(0.0)
            } else {
                200.0
            };
            // The `QTableView` is its frame: the header and the viewport sit the
            // frame width inside the rect its layout gives it.
            let (frame, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), table_height),
                egui::Sense::hover(),
            );
            let viewport = frame.shrink(FRAME_WIDTH);
            let mut viewport_ui = ui.new_child(egui::UiBuilder::new().max_rect(viewport));
            crate::widget::palette::qwidget_defaults(&mut viewport_ui);
            egui::ScrollArea::vertical()
                .max_height(viewport.height())
                .auto_shrink([false, false])
                .show(&mut viewport_ui, |ui| {
                    let widths = Self::section_widths(
                        ui,
                        &rows,
                        ui.available_width(),
                        extra_header.is_some(),
                    );
                    // Each Grid cell is Qt's cell rect, the grid line on its
                    // section's last pixel in the Grid's spacing.
                    let table = egui::Grid::new("roi_manager_table")
                        .num_columns(Self::HEADERS.len() + usize::from(extra_header.is_some()))
                        .min_col_width(0.0)
                        .min_row_height(0.0)
                        .spacing(egui::Vec2::splat(GRID_LINE_WIDTH))
                        .show(ui, |ui| {
                            for (h, width) in Self::HEADERS.into_iter().zip(widths) {
                                column_x.push(header_cell(ui, h, width).rect.min.x);
                            }
                            if let Some(h) = extra_header {
                                let font = egui::TextStyle::Body.resolve(ui.style());
                                let text = ui
                                    .painter()
                                    .layout_no_wrap(h.to_owned(), font, egui::Color32::WHITE)
                                    .size()
                                    .x;
                                let width = text.ceil() + 2.0 * HEADER_MARGIN;
                                column_x.push(header_cell(ui, h, width).rect.min.x);
                            }
                            ui.end_row();
                            header_bottom = ui.cursor().min.y;
                            for (index, row) in rows.iter().enumerate() {
                                let (mut visible, mut name) = (row.visible, row.name.clone());
                                let changed = row_cell(ui, widths[0], |ui| {
                                    let cell = ui.max_rect();
                                    roi_label_cell(ui, cell, index, &mut visible, &mut name)
                                });
                                if changed {
                                    edits.push(RoiTableEdit::Label {
                                        index,
                                        visible,
                                        name,
                                    });
                                }
                                let mut editable = row.editable;
                                let edit = row_cell(ui, widths[1], |ui| {
                                    let at = check_indicator_rect(ui.max_rect());
                                    table_checkbox(ui, &mut editable, at)
                                });
                                if edit.changed() {
                                    edits.push(RoiTableEdit::Editable { index, editable });
                                }
                                row_cell(ui, widths[2], |ui| {
                                    let cell = ui.max_rect();
                                    item_text(ui, cell, &row.kind, egui::Sense::hover(), false)
                                });
                                // silx stretches this column and elides its text.
                                let coordinates = row_cell(ui, widths[3], |ui| {
                                    let cell = ui.max_rect();
                                    let current = current == Some(index);
                                    item_text(
                                        ui,
                                        cell,
                                        &row.coordinates,
                                        egui::Sense::click(),
                                        current,
                                    )
                                });
                                if coordinates.on_hover_text("Make current").clicked() {
                                    edits.push(if current == Some(index) {
                                        RoiTableEdit::ClearCurrent
                                    } else {
                                        RoiTableEdit::MakeCurrent { index }
                                    });
                                }
                                let remove = row_cell(ui, widths[4], |ui| {
                                    let at = delete_button_rect(ui.max_rect());
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                                        icons::framed_icon_button(
                                            ui,
                                            "remove",
                                            false,
                                            true,
                                            "Remove this ROI",
                                        )
                                    })
                                    .inner
                                });
                                if remove.clicked() {
                                    edits.push(RoiTableEdit::Delete { index });
                                }
                                if extra_header.is_some() {
                                    row_cell(ui, ui.available_width(), |ui| {
                                        ui.add_space(ITEM_TEXT_MARGIN);
                                        if let Some(r) = plot.rois_mut().get_mut(index) {
                                            extra(ui, index, r);
                                        }
                                    });
                                }
                                ui.end_row();
                                row_end.push(ui.cursor().min.y);
                            }
                        });
                    sections_end = table.response.rect.max.x + GRID_LINE_WIDTH;
                });
            // Qt `QTableView`: white viewport, a line after each section, a frame.
            let mut shapes = vec![egui::Shape::rect_filled(frame, 0.0, egui::Color32::WHITE)];
            let bg = ui.visuals().panel_fill;
            let grid = egui::Stroke::new(1.0, grid_color(bg));
            // A section's grid line, and the header's bottom line, is its last pixel.
            let last_pixel = |end: f32| (end - GRID_LINE_WIDTH).floor() + GRID_LINE_WIDTH / 2.0;
            let rule = last_pixel(header_bottom);
            let header =
                egui::Rect::from_min_max(viewport.min, egui::pos2(viewport.max.x, header_bottom));
            let separators: Vec<f32> = column_x
                .iter()
                .skip(1)
                .map(|&x| x - GRID_LINE_WIDTH)
                .collect();
            shapes.extend(icons::header_view_shapes(
                bg,
                header,
                &separators,
                rule,
                frame.min.x..frame.max.x,
            ));
            // Column lines, the last section's included, run through the rows
            // only, below the header's bottom line and not into the empty viewport.
            let rows_bottom = row_end
                .last()
                .copied()
                .unwrap_or(header_bottom)
                .min(frame.max.y);
            let last_line = sections_end.floor() - GRID_LINE_WIDTH;
            for &x in separators.iter().chain([&last_line]) {
                shapes.push(egui::Shape::line_segment(
                    [
                        egui::pos2(x + 0.5, header_bottom),
                        egui::pos2(x + 0.5, rows_bottom),
                    ],
                    grid,
                ));
            }
            for &end in &row_end {
                let y = last_pixel(end);
                shapes.push(egui::Shape::line_segment(
                    [egui::pos2(frame.min.x, y), egui::pos2(frame.max.x, y)],
                    grid,
                ));
            }
            shapes.push(egui::Shape::rect_stroke(
                frame,
                0.0,
                egui::Stroke::new(1.0, frame_color(bg)),
                egui::StrokeKind::Inside,
            ));
            ui.painter().set(background, egui::Shape::Vec(shapes));
            for edit in edits {
                edit.apply(plot);
            }
        });
    }
}

/// silx `RoiModeSelector` (`tools/roi.py`): a "Mode:" label and a combo of the
/// ROI's available interaction modes, each with its description as tooltip.
/// Like silx it is not shown at all when the ROI offers one mode or none.
pub struct RoiModeSelector;

impl RoiModeSelector {
    /// silx `setRoi`: visible only for a ROI with more than one mode.
    pub fn is_visible(roi: &ManagedRoi) -> bool {
        roi.available_interaction_modes().len() > 1
    }

    /// Draw the selector for `roi`; returns the mode the user picked this frame
    /// (silx `__modeSelected` → `roi.setInteractionMode`). It does not apply it:
    /// the caller sets it on the plot so the change event fires.
    pub fn ui(
        ui: &mut egui::Ui,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        roi: &ManagedRoi,
    ) -> Option<RoiInteractionMode> {
        if !Self::is_visible(roi) {
            return None;
        }
        let current = roi.interaction_mode();
        let mut picked = None;
        qt_font_metrics::whole_ppem(ui, |ui| {
            ui.horizontal(|ui| {
                crate::widget::palette::qwidget_defaults(ui);
                ui.label("Mode:");
                icons::fusion_combo(
                    ui,
                    id_salt,
                    None,
                    None,
                    current.map_or("", RoiInteractionMode::label),
                    |ui| {
                        for &mode in roi.available_interaction_modes() {
                            if ui
                                .selectable_label(current == Some(mode), mode.label())
                                .on_hover_text(mode.description())
                                .clicked()
                                && current != Some(mode)
                            {
                                picked = Some(mode);
                            }
                        }
                    },
                );
            });
        });
        picked
    }
}

/// silx `RoiModeSelectorAction`: a [`RoiModeSelector`] bound to the plot's
/// current ROI (silx follows `roiManager.sigCurrentRoiChanged`; here the plot's
/// current ROI is read each frame, so nothing can go stale).
pub struct RoiModeSelectorAction;

impl RoiModeSelectorAction {
    /// Show the selector for `plot`'s current ROI and apply a pick through
    /// [`PlotWidget::set_roi_interaction_mode`]. Shows nothing without a current
    /// ROI.
    pub fn ui(ui: &mut egui::Ui, plot: &mut PlotWidget) {
        let Some(index) = plot.current_roi() else {
            return;
        };
        let Some(roi) = plot.rois().get(index) else {
            return;
        };
        if let Some(mode) = RoiModeSelector::ui(ui, ("roi_mode_selector", index), roi) {
            plot.set_roi_interaction_mode(index, mode);
        }
    }
}

/// What a [`CreateRoiModeAction`] does to the plot's interactive mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeChange {
    /// Leave the mode as it is.
    Keep,
    /// Create ROIs of this kind.
    Start(RoiDrawKind),
    /// Stop creating and go back to the last zoom or pan mode (silx
    /// `resetInteractiveMode`).
    Reset,
}

impl ModeChange {
    /// Apply the change to `plot`.
    pub fn apply(self, plot: &mut PlotWidget) {
        match self {
            ModeChange::Keep => {}
            ModeChange::Start(kind) => {
                plot.set_interaction_mode(PlotInteractionMode::RoiCreate(kind));
            }
            ModeChange::Reset => plot.reset_interactive_mode(),
        }
    }
}

/// silx `CreateRoiModeAction` (`tools/roi.py`): the checkable `"Add <NAME>"` action
/// that arms creation of one ROI kind on the plot. It keeps no checked flag of
/// its own — it is checked exactly while the plot is in
/// [`PlotInteractionMode::RoiCreate`] for its kind, so it cannot drift from the
/// plot. The transitions are pure functions of the plot's mode; [`Self::ui`]
/// applies them to a [`Plot2D`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateRoiModeAction {
    kind: RoiDrawKind,
    single_shot: bool,
}

impl CreateRoiModeAction {
    pub fn new(kind: RoiDrawKind) -> Self {
        Self {
            kind,
            single_shot: false,
        }
    }

    /// silx `setSingleShot`: stop creating after the first ROI is finalized.
    #[must_use]
    pub fn with_single_shot(mut self, single_shot: bool) -> Self {
        self.single_shot = single_shot;
        self
    }

    /// silx `getSingleShot`.
    pub fn single_shot(&self) -> bool {
        self.single_shot
    }

    pub fn kind(&self) -> RoiDrawKind {
        self.kind
    }

    /// The silx ROI class `NAME` of the kind (`items/roi.py`); the kinds silx has
    /// no class for (`HRange`, the Y band; silx's `HorizontalRangeROI` spans X and
    /// is our `VRange`) get an equivalent name.
    pub fn roi_name(&self) -> &'static str {
        match self.kind {
            RoiDrawKind::Point => "point markers",
            RoiDrawKind::Cross => "cross marker",
            RoiDrawKind::Line => "line ROI",
            RoiDrawKind::HLine => "horizontal line ROI",
            RoiDrawKind::VLine => "vertical line ROI",
            RoiDrawKind::Rect => "rectangle ROI",
            RoiDrawKind::Circle => "circle ROI",
            RoiDrawKind::Ellipse => "ellipse ROI",
            RoiDrawKind::Polygon => "polygon ROI",
            RoiDrawKind::HRange => "vertical range ROI",
            RoiDrawKind::VRange => "horizontal range ROI",
            RoiDrawKind::Arc => "arc ROI",
            RoiDrawKind::Band => "band ROI",
        }
    }

    /// silx `CreateRoiModeAction.__init__`: `"Add " + roiClass.NAME`.
    pub fn text(&self) -> String {
        format!("Add {}", self.roi_name())
    }

    /// silx tooltip: `"Enables the creation of " + NAME` hint.
    pub fn tooltip(&self) -> String {
        format!("Add a new {}", self.roi_name())
    }

    /// The silx ROI class `ICON`, or `add-shape-unknown` (silx's fallback) for
    /// a kind silx has no class for.
    pub fn icon_name(&self) -> &'static str {
        match self.kind {
            RoiDrawKind::Point => "add-shape-point",
            RoiDrawKind::Cross => "add-shape-cross",
            RoiDrawKind::Line => "add-shape-diagonal",
            RoiDrawKind::HLine => "add-shape-horizontal",
            RoiDrawKind::VLine => "add-shape-vertical",
            RoiDrawKind::Rect => "add-shape-rectangle",
            RoiDrawKind::Circle => "add-shape-circle",
            RoiDrawKind::Ellipse => "add-shape-ellipse",
            RoiDrawKind::Polygon => "add-shape-polygon",
            RoiDrawKind::VRange => "add-range-horizontal",
            RoiDrawKind::Arc => "add-shape-arc",
            RoiDrawKind::Band => "add-shape-rotated-rectangle",
            RoiDrawKind::HRange => "add-shape-unknown",
        }
    }

    /// Checked while the plot is creating this kind.
    pub fn is_checked(&self, mode: PlotInteractionMode) -> bool {
        mode == PlotInteractionMode::RoiCreate(self.kind)
    }

    /// What the user setting the action to `checked` does to the plot (silx
    /// `_modeChanged`: check → `roiManager.start`, uncheck → `stop` only when
    /// this action is the source). Unchecking leaves any other mode alone.
    pub fn change_on_toggle(&self, mode: PlotInteractionMode, checked: bool) -> ModeChange {
        if checked {
            ModeChange::Start(self.kind)
        } else if self.is_checked(mode) {
            ModeChange::Reset
        } else {
            ModeChange::Keep
        }
    }

    /// What a finalized ROI does to the plot (silx `finalizeRoi`): a
    /// single-shot action stops creating, anything else keeps going.
    pub fn change_on_roi_created(&self, mode: PlotInteractionMode) -> ModeChange {
        if self.single_shot && self.is_checked(mode) {
            ModeChange::Reset
        } else {
            ModeChange::Keep
        }
    }

    /// Draw the toggle button and apply a click to `plot`. `roi_created` is
    /// [`PlotResponse::roi_created`](crate::PlotResponse) of the frame, which
    /// drives the single-shot stop. Falls back to the text button when the icon
    /// is not bundled.
    pub fn ui(
        &self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        roi_created: bool,
    ) -> egui::Response {
        if roi_created {
            self.change_on_roi_created(plot.interaction_mode())
                .apply(plot);
        }
        let checked = self.is_checked(plot.interaction_mode());
        let response = qt_font_metrics::whole_ppem(ui, |ui| {
            if icons::svg_source(self.icon_name()).is_some() {
                icons::icon_button_sized(
                    ui,
                    self.icon_name(),
                    TOOLBAR_ICON_PX,
                    checked,
                    true,
                    &self.tooltip(),
                )
            } else {
                ui.add(egui::Button::new(self.text()).selected(checked))
                    .on_hover_text(self.tooltip())
            }
        });
        if response.clicked() {
            self.change_on_toggle(plot.interaction_mode(), !checked)
                .apply(plot);
        }
        response
    }
}

/// The ROI's parameters as silx's table "Coordinates" column shows them
/// (`RegionOfInterestTableWidget._getReadableRoiDescription`: the text between
/// the parentheses of `str(roi)`, title-cased).
pub fn roi_description(roi: &Roi) -> String {
    let f = |v: f64| format!("{v:.6}");
    let s = match roi {
        Roi::Point { x, y } => format!("{} {}", f(*x), f(*y)),
        Roi::Cross { center } => format!("{} {}", f(center.0), f(center.1)),
        Roi::Line { start, end } => format!(
            "start: {} {}; end: {} {}",
            f(start.0),
            f(start.1),
            f(end.0),
            f(end.1)
        ),
        Roi::HLine { y } => format!("y: {}", f(*y)),
        Roi::VLine { x } => format!("x: {}", f(*x)),
        Roi::Rect { x, y } => format!(
            "origin: {} {}; width: {}; height: {}",
            f(x.0),
            f(y.0),
            f(x.1 - x.0),
            f(y.1 - y.0)
        ),
        Roi::Circle { center, radius } => format!(
            "center: {} {}; radius: {};",
            f(center.0),
            f(center.1),
            f(*radius)
        ),
        Roi::Ellipse { center, .. } => {
            // silx reports the major / minor radius and the major axis angle.
            let (major, minor, orientation) = roi.ellipse_major_minor().unwrap_or_default();
            format!(
                "center: {} {}; major radius: {}: minor radius: {}; orientation: {}",
                f(center.0),
                f(center.1),
                f(major),
                f(minor),
                f(orientation)
            )
        }
        Roi::Polygon { vertices } => vertices
            .iter()
            .map(|v| format!("{} {}", f(v.0), f(v.1)))
            .collect::<Vec<_>>()
            .join("; "),
        Roi::HRange { y } => format!("min: {}; max: {}", f(y.0), f(y.1)),
        Roi::VRange { x } => format!("min: {}; max: {}", f(x.0), f(x.1)),
        Roi::Arc(ArcGeometry::Circle {
            center,
            radius,
            weight,
            start_angle,
            end_angle,
        }) => format!(
            "center: {} {}; radius: {} {}; angles: {} {}",
            f(center.0),
            f(center.1),
            f((radius - weight / 2.0).max(0.0)),
            f(radius + weight / 2.0),
            f(*start_angle),
            f(*end_angle)
        ),
        // silx `ArcROI.__str__` has no geometry to report for a straight band.
        Roi::Arc(ArcGeometry::Rect { .. }) => "invalid".to_owned(),
        // silx `BandROI.__str__` formats with `%g`, not `%f`.
        Roi::Band { begin, end, width } => format!(
            "begin=({}, {}), end=({}, {}), width={}",
            crate::widget::stats_widget::format_g_python(begin.0, 6),
            crate::widget::stats_widget::format_g_python(begin.1, 6),
            crate::widget::stats_widget::format_g_python(end.0, 6),
            crate::widget::stats_widget::format_g_python(end.1, 6),
            crate::widget::stats_widget::format_g_python(*width, 6)
        ),
    };
    title_case(&s)
}

/// Python `str.title()`: the first letter of each alphabetic run upper-cased,
/// the rest lower-cased.
fn title_case(s: &str) -> String {
    let mut prev_alpha = false;
    s.chars()
        .map(|c| {
            let out = if c.is_alphabetic() {
                if prev_alpha {
                    c.to_lowercase().next().unwrap_or(c)
                } else {
                    c.to_uppercase().next().unwrap_or(c)
                }
            } else {
                c
            };
            prev_alpha = c.is_alphabetic();
            out
        })
        .collect()
}

/// A short human-readable kind label for a ROI, for the list UI (silx
/// `RegionOfInterest.SHORT_NAME`).
fn roi_kind(roi: &Roi) -> &'static str {
    match roi {
        Roi::Rect { .. } => "rectangle",
        // silx `HorizontalRangeROI` ("hrange") spans X: our `VRange`. The Y
        // range has no silx class.
        Roi::VRange { .. } => "hrange",
        Roi::HRange { .. } => "vrange",
        Roi::HLine { .. } => "hline",
        Roi::VLine { .. } => "vline",
        Roi::Point { .. } => "point",
        Roi::Cross { .. } => "cross",
        Roi::Line { .. } => "line",
        Roi::Polygon { .. } => "polygon",
        Roi::Circle { .. } => "circle",
        Roi::Ellipse { .. } => "ellipse",
        Roi::Arc(_) => "arc",
        Roi::Band { .. } => "band",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_range_kind_carries_the_silx_horizontal_range_class_icon_and_name() {
        // silx HorizontalRangeROI spans an X range with two vertical markers:
        // our VRange. The Y-range kind has no silx class.
        let x_range = CreateRoiModeAction::new(RoiDrawKind::VRange);
        assert_eq!(x_range.icon_name(), "add-range-horizontal");
        assert_eq!(x_range.roi_name(), "horizontal range ROI");
        let y_range = CreateRoiModeAction::new(RoiDrawKind::HRange);
        assert_eq!(y_range.icon_name(), "add-shape-unknown");
        assert_ne!(y_range.roi_name(), x_range.roi_name());
    }

    #[test]
    fn every_creation_action_has_a_bundled_icon() {
        for kind in CREATE_ROI_KINDS {
            let a = CreateRoiModeAction::new(kind);
            assert!(
                icons::svg_source(a.icon_name()).is_some(),
                "{kind:?}: {}",
                a.icon_name()
            );
        }
    }

    #[test]
    fn manager_offers_one_creation_action_per_silx_roi_class_with_single_shot() {
        let m = RoiManagerWidget::new().with_single_shot(true);
        let actions = m.create_actions();
        assert_eq!(actions.len(), 12);
        assert_eq!(actions[0].kind(), RoiDrawKind::Point);
        assert_eq!(actions[11].kind(), RoiDrawKind::Band);
        assert!(actions.iter().all(CreateRoiModeAction::single_shot));
        assert!(
            RoiManagerWidget::new()
                .create_actions()
                .iter()
                .all(|a| !a.single_shot())
        );
    }

    #[test]
    fn roi_created_is_latched_until_the_next_ui() {
        let mut m = RoiManagerWidget::new();
        m.set_roi_created(None);
        assert!(!m.roi_created);
        m.set_roi_created(Some(0));
        m.set_roi_created(None);
        assert!(m.roi_created);
    }

    #[test]
    fn create_roi_mode_action_text_and_icon_follow_the_silx_class() {
        let a = CreateRoiModeAction::new(RoiDrawKind::Rect);
        assert_eq!(a.text(), "Add rectangle ROI");
        assert_eq!(a.icon_name(), "add-shape-rectangle");
        let a = CreateRoiModeAction::new(RoiDrawKind::Band);
        assert_eq!(a.text(), "Add band ROI");
        assert_eq!(a.icon_name(), "add-shape-rotated-rectangle");
        assert_eq!(
            CreateRoiModeAction::new(RoiDrawKind::Point).text(),
            "Add point markers"
        );
        assert_eq!(
            CreateRoiModeAction::new(RoiDrawKind::HRange).icon_name(),
            "add-shape-unknown"
        );
    }

    #[test]
    fn create_roi_mode_action_checked_state_is_the_plot_mode() {
        let a = CreateRoiModeAction::new(RoiDrawKind::Circle);
        let armed = PlotInteractionMode::RoiCreate(RoiDrawKind::Circle);
        assert!(a.is_checked(armed));
        assert!(!a.is_checked(PlotInteractionMode::RoiCreate(RoiDrawKind::Rect)));
        assert!(!a.is_checked(PlotInteractionMode::Zoom));
        assert_eq!(
            a.change_on_toggle(PlotInteractionMode::Zoom, true),
            ModeChange::Start(RoiDrawKind::Circle)
        );
        assert_eq!(a.change_on_toggle(armed, false), ModeChange::Reset);
        // Unchecking while another action's creation runs does not stop it.
        let other = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        assert_eq!(a.change_on_toggle(other, false), ModeChange::Keep);
    }

    #[test]
    fn unchecking_returns_to_the_last_pan_or_zoom_mode() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = PlotWidget::new(&rs, 0);
        plot.set_interaction_mode(PlotInteractionMode::Pan);
        let a = CreateRoiModeAction::new(RoiDrawKind::Rect).with_single_shot(true);

        a.change_on_toggle(plot.interaction_mode(), true)
            .apply(&mut plot);
        assert_eq!(
            plot.interaction_mode(),
            PlotInteractionMode::RoiCreate(RoiDrawKind::Rect)
        );
        a.change_on_toggle(plot.interaction_mode(), false)
            .apply(&mut plot);
        assert_eq!(plot.interaction_mode(), PlotInteractionMode::Pan);

        a.change_on_toggle(plot.interaction_mode(), true)
            .apply(&mut plot);
        a.change_on_roi_created(plot.interaction_mode())
            .apply(&mut plot);
        assert_eq!(plot.interaction_mode(), PlotInteractionMode::Pan);
    }

    #[test]
    fn create_roi_mode_action_single_shot_stops_after_the_first_roi() {
        let armed = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let a = CreateRoiModeAction::new(RoiDrawKind::Line);
        assert!(!a.single_shot());
        assert_eq!(a.change_on_roi_created(armed), ModeChange::Keep);
        let a = a.with_single_shot(true);
        assert_eq!(a.change_on_roi_created(armed), ModeChange::Reset);
        // A ROI created under another action's session is not ours to stop.
        let other = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        assert_eq!(a.change_on_roi_created(other), ModeChange::Keep);
    }

    #[test]
    fn mode_selector_is_visible_only_with_several_modes() {
        let arc = ManagedRoi::new(Roi::Arc(ArcGeometry::Circle {
            center: (0.0, 0.0),
            radius: 1.0,
            weight: 0.5,
            start_angle: 0.0,
            end_angle: 1.0,
        }));
        assert!(RoiModeSelector::is_visible(&arc));
        let rect = ManagedRoi::new(Roi::Rect {
            x: (0.0, 1.0),
            y: (0.0, 1.0),
        });
        assert!(!RoiModeSelector::is_visible(&rect));
        let mut band = ManagedRoi::new(Roi::Band {
            begin: (0.0, 0.0),
            end: (1.0, 0.0),
            width: 1.0,
        });
        assert!(RoiModeSelector::is_visible(&band));
        // Restricted to one mode the selector hides, as silx's does.
        band.set_available_interaction_modes(&[RoiInteractionMode::BandUnbounded]);
        assert!(!RoiModeSelector::is_visible(&band));
    }

    #[test]
    fn description_is_the_title_cased_str_params() {
        // silx `_getReadableRoiDescription`: params of `str(roi)`, `.title()`.
        assert_eq!(
            roi_description(&Roi::Rect {
                x: (1.0, 4.0),
                y: (2.0, 3.0)
            }),
            "Origin: 1.000000 2.000000; Width: 3.000000; Height: 1.000000"
        );
        assert_eq!(roi_description(&Roi::HLine { y: 2.5 }), "Y: 2.500000");
        assert_eq!(roi_description(&Roi::VLine { x: -1.0 }), "X: -1.000000");
        assert_eq!(
            roi_description(&Roi::Point { x: 1.0, y: 2.0 }),
            "1.000000 2.000000"
        );
        assert_eq!(
            roi_description(&Roi::Line {
                start: (0.0, 1.0),
                end: (2.0, 3.0)
            }),
            "Start: 0.000000 1.000000; End: 2.000000 3.000000"
        );
        assert_eq!(
            roi_description(&Roi::Circle {
                center: (1.0, 2.0),
                radius: 3.0
            }),
            "Center: 1.000000 2.000000; Radius: 3.000000;"
        );
        assert_eq!(
            roi_description(&Roi::VRange { x: (1.0, 2.0) }),
            "Min: 1.000000; Max: 2.000000"
        );
        assert_eq!(
            roi_description(&Roi::Polygon {
                vertices: vec![(0.0, 1.0), (2.0, 3.0)]
            }),
            "0.000000 1.000000; 2.000000 3.000000"
        );
    }

    #[test]
    fn band_description_prints_signed_zero_and_non_finite_like_percent_g() {
        // Python `"%g" % -0.0` is "-0"; `"%g" % nan` is "nan".
        let band = Roi::Band {
            begin: (-0.0, f64::NAN),
            end: (f64::INFINITY, 1e-5),
            width: 1234567.0,
        };
        assert_eq!(
            roi_description(&band),
            "Begin=(-0, Nan), End=(Inf, 1E-05), Width=1.23457E+06"
        );
    }

    #[test]
    fn ellipse_and_band_descriptions_follow_silx_str() {
        // silx `EllipseROI.__str__` reports major/minor radius and the major
        // axis angle; `BandROI.__str__` formats with `%g`.
        assert_eq!(
            roi_description(&Roi::Ellipse {
                center: (1.0, 2.0),
                radii: (2.0, 5.0),
                orientation: std::f64::consts::FRAC_PI_2
            }),
            "Center: 1.000000 2.000000; Major Radius: 5.000000: Minor Radius: 2.000000; \
             Orientation: 1.570796"
        );
        assert_eq!(
            roi_description(&Roi::Band {
                begin: (0.0, 1.5),
                end: (2.0, 3.0),
                width: 0.00001
            }),
            "Begin=(0, 1.5), End=(2, 3), Width=1E-05"
        );
    }

    #[test]
    fn kind_label_is_the_silx_short_name() {
        // silx `HorizontalRangeROI.SHORT_NAME` is "hrange" and spans X: our
        // VRange.
        assert_eq!(roi_kind(&Roi::VRange { x: (0.0, 1.0) }), "hrange");
    }

    fn test_plot() -> PlotWidget {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        PlotWidget::new(&rs, 0)
    }

    /// Noto Sans at `pt` in `ctx`'s Body and Button styles, as a Qt host's
    /// application font sets both; `None` when Noto Sans is not installed.
    fn with_noto_pt(ctx: &egui::Context, pt: f32) -> Option<()> {
        crate::widget::mask_tools::panel_hint_tests::with_noto(ctx)?;
        ctx.all_styles_mut(|s| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles
                    .insert(style, egui::FontId::proportional(pt * 96.0 / 72.0));
            }
        });
        Some(())
    }

    /// Qt's Fusion `QComboBox` at its `sizeHint` height in the host font:
    /// silx's `RoiModeSelector` combo, read offscreen in Noto Sans, is 25 px
    /// at 9 pt and 34 px at 14 pt, and the table's line-style combo (an
    /// rsplot extra) is the same box.
    #[test]
    fn roi_combos_are_fusion_boxes_in_the_host_font() {
        use egui_kittest::kittest::Queryable;
        for (pt, height) in [(9.0, 25.0), (14.0, 34.0)] {
            let mut plot = test_plot();
            let band = plot.add_roi(Roi::Band {
                begin: (0.0, 0.0),
                end: (4.0, 4.0),
                width: 1.0,
            });
            plot.set_current_roi(Some(band));
            let app = std::rc::Rc::new(std::cell::RefCell::new((RoiManagerWidget::new(), plot)));
            let app_ui = app.clone();
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(900.0, 300.0))
                .build_ui(move |ui| {
                    let (manager, plot) = &mut *app_ui.borrow_mut();
                    manager.panel(ui, plot, true);
                });
            if with_noto_pt(&harness.ctx, pt).is_none() {
                return;
            }
            harness.run();
            let combos: Vec<_> = harness
                .get_all_by_role(egui::accesskit::Role::ComboBox)
                .map(|c| c.rect())
                .collect();
            assert_eq!(combos.len(), 2, "mode combo and line-style combo");
            for c in combos {
                assert_eq!(c.height(), height, "{pt} pt: {c:?}");
            }
        }
    }

    /// silx's ROI dock has no "Clear all" button; a host opts in.
    #[test]
    fn clear_all_is_hidden_unless_the_host_opts_in() {
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        let app = std::rc::Rc::new(std::cell::RefCell::new((RoiManagerWidget::new(), plot)));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 300.0))
            .build_ui(move |ui| {
                let (manager, plot) = &mut *app_ui.borrow_mut();
                manager.panel(ui, plot, false);
            });
        h.run();
        assert!(h.query_by_label("Clear all").is_none());
    }

    /// egui's own widgets in the panel draw at the whole ppem: "Clear all" is
    /// an egui `Button`, here in a 12.5 px host Button style.
    #[test]
    fn egui_buttons_in_the_panel_draw_at_the_whole_ppem() {
        use crate::test_util::HeadlessRun;
        let mut plot = test_plot();
        plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        let mut manager = RoiManagerWidget::new().with_clear_all(true);
        let ctx = egui::Context::default();
        let host = egui::FontId::proportional(12.5);
        // egui 0.36 draws a Button's text in Body (widget_style.rs:137); a
        // Qt host's application font sets both.
        ctx.all_styles_mut(|s| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles.insert(style, host.clone());
            }
        });
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 300.0),
            )),
            ..Default::default()
        };
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(input.clone(), |ui| manager.panel(ui, &mut plot, false));
        }
        let drawn = qt_font_metrics::text_font(&ctx, &host);
        assert_ne!(
            drawn.size, host.size,
            "the host size must be a fractional ppem"
        );
        let sizes = qt_font_metrics::drawn_text_sizes(&out);
        let clear: Vec<_> = sizes.iter().filter(|(t, _)| t == "Clear all").collect();
        assert_eq!(clear, [&("Clear all".to_owned(), drawn.size)]);
    }

    /// silx's `RegionOfInterestTableWidget` takes all the height the dock
    /// leaves: its white viewport and frame run to the bottom, with "Clear all"
    /// (an rsplot extra) pinned under it.
    #[test]
    fn table_viewport_fills_the_height_above_clear_all() {
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        let height = 400.0;
        let app = std::rc::Rc::new(std::cell::RefCell::new((
            RoiManagerWidget::new().with_clear_all(true),
            plot,
        )));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, height))
            .build_ui(move |ui| {
                let (manager, plot) = &mut *app_ui.borrow_mut();
                manager.panel(ui, plot, false);
            });
        h.run();
        let clear = h.get_by_label("Clear all").rect();
        // The harness frames the ui with an 8 px outer margin.
        assert_eq!(
            clear.max.y,
            height - 8.0 - f32::from(LAYOUT_MARGIN),
            "Clear all {clear:?}"
        );
        drop(h);

        let (manager, mut plot) = std::rc::Rc::try_unwrap(app).ok().unwrap().into_inner();
        let mut manager = manager;
        let ctx = egui::Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, height),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| manager.panel(ui, &mut plot, false));
        out.textures_delta.clear();
        fn flatten(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
                other => out.push(other),
            }
        }
        let mut flat = Vec::new();
        for clipped in out.shapes {
            flatten(clipped.shape, &mut flat);
        }
        let viewport = flat
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r)
                    if r.fill == egui::Color32::WHITE && r.rect.width() > 200.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .next()
            .expect("table viewport");
        assert!(
            viewport.max.y > clear.min.y - 10.0,
            "viewport {viewport:?} stops short of Clear all {clear:?}"
        );
    }

    /// silx's `QTableView` is its frame: the frame spans the rect the layout
    /// gives the table, and the header and the sections fill the viewport
    /// `PM_DefaultFrameWidth` inside it.
    #[test]
    fn table_frame_is_the_table_geometry() {
        let (width, height) = (307.0, 300.0);
        let ctx = egui::Context::default();
        if with_noto_pt(&ctx, 9.0).is_none() {
            return;
        }
        let shapes = table_shapes_of(width, 1, &ctx);
        let frame = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r)
                    if r.stroke.color == fusion_frame() && r.rect.width() > 100.0 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .expect("table frame");
        assert_eq!(
            frame,
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))
        );
        let viewport = frame.shrink(FRAME_WIDTH);
        let header = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Mesh(m)
                    if m.texture_id == egui::TextureId::default()
                        && m.calc_bounds().width() > 100.0 =>
                {
                    Some(m.calc_bounds())
                }
                _ => None,
            })
            .expect("header section");
        assert_eq!(header.min, viewport.min, "{header:?}");
        assert_eq!(header.max.x, viewport.max.x, "{header:?}");
        // The last section, the delete column, ends at the viewport's edge,
        // its grid line on the viewport's last pixel.
        let mut columns: Vec<f32> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == fusion_grid() && points[0].x == points[1].x =>
                {
                    Some(points[0].x + 0.5)
                }
                _ => None,
            })
            .collect();
        columns.sort_by(f32::total_cmp);
        assert_eq!(columns.last(), Some(&viewport.max.x));
    }

    /// silx's Label column is plain item text (a `QTableWidgetItem` with a check
    /// box), editable by double-click, not a permanent line edit.
    #[test]
    fn label_cell_is_plain_text_until_edited() {
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        let i = plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        plot.set_roi_name(i, "Initial ROI");
        let app = std::rc::Rc::new(std::cell::RefCell::new((RoiManagerWidget::new(), plot)));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 300.0))
            .build_ui(move |ui| {
                let (manager, plot) = &mut *app_ui.borrow_mut();
                manager.panel(ui, plot, false);
            });
        h.run();
        assert!(h.query_by_label("Initial ROI").is_some());
        assert_eq!(
            h.query_all_by_role(egui::accesskit::Role::TextInput)
                .count(),
            0
        );
    }

    /// silx edits the Label with `QStyledItemDelegate`'s default editor, read
    /// offscreen at Noto 9 pt: a frameless, left-aligned `QExpandingLineEdit`
    /// at the cell's `SE_ItemViewItemText` (20, 0, 79, 29) in its 99x29 cell,
    /// filled with Base, its text 2 px in and its line (29 - 17 + 1) / 2 = 6
    /// px down, so "abc"'s baseline is 19 px below the cell's top.
    #[test]
    fn the_label_editor_is_qt_s_frameless_delegate_line_edit() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        let i = plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        plot.set_roi_name(i, "abc");
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(500.0, 300.0))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                RegionOfInterestTableWidget::ui(ui, &mut plot);
            });
        if with_noto(&h.ctx).is_none() {
            return;
        }
        set_body_pt(&h.ctx, 9.0);
        h.run();
        h.ctx
            .data_mut(|d| d.insert_temp(egui::Id::new(("roi_name_edit", 0usize)), true));
        h.run();
        // The Label cell's check indicator, the row's leftmost, is at (3, 7)
        // in the cell.
        let check = h
            .query_all_by_role(Role::CheckBox)
            .map(|n| n.rect().min)
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        let cell = check - egui::vec2(3.0, 7.0);
        let editor = h.get_by_role(Role::TextInput).rect();
        assert_eq!(
            editor,
            egui::Rect::from_min_size(cell + egui::vec2(20.0, 0.0), egui::vec2(79.0, 29.0))
        );
        let mut text = None;
        let mut panels = Vec::new();
        for clipped in &h.output().shapes {
            match &clipped.shape {
                egui::Shape::Text(t) if t.galley.text() == "abc" => {
                    let row = &t.galley.rows[0];
                    text = Some((t.pos.x, t.pos.y + row.pos.y + row.glyphs[0].pos.y));
                }
                egui::Shape::Rect(r) if r.rect == editor => {
                    panels.push((r.fill, r.stroke.width));
                }
                _ => {}
            }
        }
        assert_eq!(text, Some((editor.min.x + 2.0, cell.y + 19.0)));
        assert_eq!(panels, [(egui::Color32::WHITE, 0.0)]);
    }

    /// The Label editor is its delegate's: typing changes no name until
    /// Enter or losing focus commits it, and Escape reverts it
    /// (qabstractitemdelegate.cpp:488-529, roi.py:1307-1320).
    #[test]
    fn the_label_editor_commits_on_enter_or_focus_out_and_escape_reverts() {
        use crate::widget::form::line_edit_keys::type_into;
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        let i = plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        plot.set_roi_name(i, "abc");
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(500.0, 300.0))
            .build_ui_state(
                |ui, plot: &mut PlotWidget| {
                    RegionOfInterestTableWidget::ui(ui, plot);
                },
                plot,
            );
        let open = |h: &mut egui_kittest::Harness<'_, PlotWidget>| {
            h.ctx
                .data_mut(|d| d.insert_temp(egui::Id::new(("roi_name_edit", 0usize)), true));
            h.run();
        };
        let name = |h: &egui_kittest::Harness<'_, PlotWidget>| h.state().rois()[0].name.clone();
        let editors = |h: &egui_kittest::Harness<'_, PlotWidget>| {
            h.query_all_by_role(Role::TextInput).count()
        };

        open(&mut h);
        type_into(&mut h, 0, "xyz");
        assert_eq!(name(&h), "abc", "typing commits nothing");
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!((name(&h), editors(&h)), ("abc".into(), 0), "Escape");

        open(&mut h);
        type_into(&mut h, 0, "xyz");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!((name(&h), editors(&h)), ("xyz".into(), 0), "Enter");

        open(&mut h);
        type_into(&mut h, 0, "uvw");
        h.ctx.memory_mut(|m| m.stop_text_input());
        h.run();
        h.run();
        assert_eq!((name(&h), editors(&h)), ("uvw".into(), 0), "focus-out");
    }

    /// Fusion metrics of silx's table: the header over rows 30 px apart (a
    /// 25 px delete button plus its cell margins), so a row's text sits 25 px
    /// below the header's.
    #[test]
    fn rows_are_25px_below_the_header_text() {
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        let app = std::rc::Rc::new(std::cell::RefCell::new((RoiManagerWidget::new(), plot)));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 300.0))
            .build_ui(move |ui| {
                let (manager, plot) = &mut *app_ui.borrow_mut();
                manager.panel(ui, plot, false);
            });
        h.run();
        let header = h.get_by_label("Kind").rect().center().y;
        let rows: Vec<f32> = h
            .get_all_by_label("Rectangle")
            .map(|n| n.rect().center().y)
            .collect();
        assert_eq!(rows.len(), 2);
        assert!((rows[0] - header - 25.0).abs() <= 1.0, "{header} {rows:?}");
        assert!((rows[1] - rows[0] - 30.0).abs() <= 1.0, "{rows:?}");
    }

    #[test]
    fn table_rows_follow_the_silx_columns() {
        let mut plot = test_plot();
        let a = plot.add_roi(Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        });
        plot.set_roi_name(a, "box");
        plot.set_roi_visible(a, false);
        let b = plot.add_roi(Roi::VRange { x: (0.0, 2.0) });
        plot.rois_mut()[b].editable = false;

        assert_eq!(
            RegionOfInterestTableWidget::HEADERS,
            ["Label", "Edit", "Kind", "Coordinates", ""]
        );
        let rows = RegionOfInterestTableWidget::rows(&plot);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (
                rows[0].visible,
                rows[0].name.as_str(),
                rows[0].kind.as_str()
            ),
            (false, "box", "Rectangle")
        );
        assert_eq!(
            rows[0].coordinates,
            "Origin: 1.000000 2.000000; Width: 3.000000; Height: 1.000000"
        );
        assert_eq!((rows[1].editable, rows[1].kind.as_str()), (false, "Hrange"));
    }

    #[test]
    fn table_edits_change_the_roi_like_silx_item_changed() {
        let mut plot = test_plot();
        let a = plot.add_roi(Roi::HLine { y: 1.0 });
        let b = plot.add_roi(Roi::VLine { x: 2.0 });

        // Column 0 sets both the visibility and the name.
        RoiTableEdit::Label {
            index: a,
            visible: false,
            name: "h".into(),
        }
        .apply(&mut plot);
        assert!(!plot.rois()[a].visible);
        assert_eq!(plot.rois()[a].name, "h");

        RoiTableEdit::Editable {
            index: b,
            editable: false,
        }
        .apply(&mut plot);
        assert!(!plot.rois()[b].editable);

        // The delete button removes the row's ROI.
        RoiTableEdit::Delete { index: a }.apply(&mut plot);
        assert_eq!(plot.rois().len(), 1);
        assert_eq!(plot.rois()[0].roi, Roi::VLine { x: 2.0 });
    }

    #[test]
    fn rect_description_keeps_the_given_origin_and_signed_size() {
        // silx `RectangleROI.setGeometry(origin, size)` stores the origin as
        // given; a negative size is not normalised, and `str()` reports both.
        let reversed = Roi::Rect {
            x: (4.0, 1.0),
            y: (3.0, 2.0),
        };
        assert_eq!(
            roi_description(&reversed),
            "Origin: 4.000000 3.000000; Width: -3.000000; Height: -1.000000"
        );
        // The label handle sits on that origin too.
        assert_eq!(reversed.label_position(), Some((4.0, 3.0)));
    }

    #[test]
    fn manager_rows_come_from_the_table_and_keep_the_appearance_controls() {
        use egui_kittest::kittest::Queryable;
        use std::{cell::RefCell, rc::Rc};

        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = Plot2D::new(&rs, 0);
        let rect = Roi::Rect {
            x: (1.0, 2.0),
            y: (1.0, 2.0),
        };
        let coords = roi_description(&rect);
        plot.add_roi(rect);
        let other = plot.add_roi(Roi::Rect {
            x: (5.0, 6.0),
            y: (5.0, 6.0),
        });
        let other_coords = roi_description(&plot.rois()[other].roi);

        let app = Rc::new(RefCell::new((RoiManagerWidget::new(), plot)));
        let app_ui = app.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(700.0, 300.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                let (manager, plot) = &mut *app_ui.borrow_mut();
                manager.ui(ui, plot);
            });
        harness.step();

        for header in ["Label", "Edit", "Kind", "Coordinates"] {
            assert!(harness.query_by_label(header).is_some(), "{header}");
        }
        assert!(harness.query_by_label(&coords).is_some());
        // The appearance controls stay next to the table columns.
        assert!(harness.query_all_by_label("fill").count() >= 2);
        // Each row's line width is a `QDoubleSpinBox` that takes typed text.
        let width = |h: &egui_kittest::Harness<'_>| {
            h.query_all_by_role_and_label(egui::accesskit::Role::SpinButton, "W:")
                .map(|n| n.value().unwrap_or_default())
                .collect::<Vec<_>>()
        };
        assert_eq!(width(&harness), ["1.00", "1.00"]);
        harness
            .query_all_by_role_and_label(egui::accesskit::Role::SpinButton, "W:")
            .next()
            .expect("width")
            .click();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run();
        harness
            .query_all_by_role_and_label(egui::accesskit::Role::SpinButton, "W:")
            .next()
            .expect("width")
            .type_text("3");
        harness.run();
        assert_eq!(app.borrow().1.rois()[0].line_width, 3.0);
        assert_eq!(width(&harness), ["3", "1.00"]);

        harness.get_by_label(&other_coords).click();
        harness.run();
        assert_eq!(app.borrow().1.current_roi(), Some(other));
        // Clicking the current row again clears the selection.
        harness.get_by_label(&other_coords).click();
        harness.run();
        assert_eq!(app.borrow().1.current_roi(), None);
    }
    /// silx `plotInteractiveImageROI.py`'s dock: a `QToolBar` of 16 px
    /// creation actions in one row (24 x 23 buttons, 25 px apart) above the
    /// `RegionOfInterestTableWidget`.
    #[test]
    fn creation_toolbar_is_one_row_of_16px_buttons_above_the_table() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = Plot2D::new(&rs, 0);
        plot.add_roi(Roi::Rect {
            x: (1.0, 2.0),
            y: (1.0, 2.0),
        });
        let mut manager = RoiManagerWidget::new();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(400.0, 300.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| manager.ui(ui, &mut plot));
        harness.step();
        harness
            .render()
            .unwrap()
            .save("/tmp/claude-1000/roi_now.png")
            .unwrap();
        let label = harness
            .get_by_label("Label")
            .accesskit_node()
            .raw_bounds()
            .unwrap();
        // 24 px wide buttons above the table header (its delete button is
        // one too, but below).
        let buttons: Vec<_> = harness
            .get_all_by_role(egui::accesskit::Role::Button)
            .map(|n| n.accesskit_node().raw_bounds().unwrap())
            .filter(|r| r.x1 - r.x0 == 24.0 && r.y1 < label.y0)
            .collect();
        assert_eq!(buttons.len(), CREATE_ROI_KINDS.len());
        for (i, r) in buttons.iter().enumerate() {
            assert_eq!(r.y0, buttons[0].y0, "one row");
            assert_eq!(r.y1 - r.y0, 23.0, "button height");
            assert_eq!(r.x0 - buttons[0].x0, 25.0 * i as f64, "25 px pitch");
        }
    }

    /// The shapes `RegionOfInterestTableWidget::ui` paints for one ROI, light theme.
    fn table_shapes() -> Vec<egui::Shape> {
        table_shapes_at(500.0)
    }

    fn table_shapes_at(width: f32) -> Vec<egui::Shape> {
        table_shapes_of(width, 1, &egui::Context::default())
    }

    /// [`grid_color`] and [`frame_color`] under `palette::fusion_visuals`.
    fn fusion_grid() -> egui::Color32 {
        grid_color(crate::widget::palette::fusion_visuals().panel_fill)
    }

    fn fusion_frame() -> egui::Color32 {
        frame_color(crate::widget::palette::fusion_visuals().panel_fill)
    }

    /// The shapes the table paints for `rois` ROIs, each named "roi", in
    /// `ctx`'s fonts.
    fn table_shapes_of(width: f32, rois: usize, ctx: &egui::Context) -> Vec<egui::Shape> {
        table_shapes_in(width, rois, ctx, crate::widget::palette::fusion_visuals())
    }

    /// [`table_shapes_of`] under `visuals`.
    fn table_shapes_in(
        width: f32,
        rois: usize,
        ctx: &egui::Context,
        visuals: egui::Visuals,
    ) -> Vec<egui::Shape> {
        table_clipped_shapes_in(width, rois, ctx, visuals)
            .into_iter()
            .map(|(_, shape)| shape)
            .collect()
    }

    /// [`table_shapes_in`], each shape with its clip rect.
    fn table_clipped_shapes_in(
        width: f32,
        rois: usize,
        ctx: &egui::Context,
        visuals: egui::Visuals,
    ) -> Vec<(egui::Rect, egui::Shape)> {
        let mut plot = test_plot();
        for _ in 0..rois {
            let i = plot.add_roi(Roi::Rect {
                x: (1.0, 4.0),
                y: (2.0, 3.0),
            });
            plot.set_roi_name(i, "roi");
        }
        ctx.set_visuals(visuals);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 300.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| RegionOfInterestTableWidget::ui(ui, &mut plot));
        out.textures_delta.clear();
        fn flatten(clip: egui::Rect, shape: egui::Shape, out: &mut Vec<(egui::Rect, egui::Shape)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(clip, s, out)),
                other => out.push((clip, other)),
            }
        }
        let mut flat = Vec::new();
        for clipped in out.shapes {
            flatten(clipped.clip_rect, clipped.shape, &mut flat);
        }
        flat
    }

    /// The grid and frame colours of silx's ROI table, measured over these
    /// window colours, which the table takes from the panel fill.
    #[test]
    fn grid_and_frame_colours_follow_the_window_colour() {
        for (window, grid, frame) in [
            (239, 199, 184),
            (200, 167, 154),
            (120, 100, 93),
            (30, 25, 23),
        ] {
            let mut visuals = crate::widget::palette::fusion_visuals();
            visuals.panel_fill = egui::Color32::from_gray(window);
            let shapes = table_shapes_in(500.0, 1, &egui::Context::default(), visuals);
            let lines: std::collections::BTreeSet<u8> = shapes
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::LineSegment { stroke, .. } => Some(stroke.color.r()),
                    _ => None,
                })
                .collect();
            assert!(lines.contains(&grid), "{window}: {lines:?}");
            let outline = shapes.iter().find_map(|s| match s {
                egui::Shape::Rect(r) if r.rect.width() > 100.0 && r.stroke.width > 0.0 => {
                    Some(r.stroke.color.r())
                }
                _ => None,
            });
            assert_eq!(outline, Some(frame), "{window}");
        }
    }

    /// Qt's `QTableView` grid (`showGrid`) and frame: a line between every
    /// pair of columns and rows, inside an outline.
    #[test]
    fn table_has_a_grid_and_a_frame() {
        let shapes = table_shapes();
        let (mut vertical, mut horizontal, mut frame) = (0, 0, 0);
        for shape in &shapes {
            match shape {
                egui::Shape::LineSegment { points, stroke } if stroke.color == fusion_grid() => {
                    if points[0].x == points[1].x {
                        vertical += 1;
                    } else {
                        horizontal += 1;
                    }
                }
                egui::Shape::Rect(r)
                    if r.stroke.color == fusion_frame() && r.rect.width() > 100.0 =>
                {
                    frame += 1;
                }
                _ => {}
            }
        }
        assert_eq!(vertical, 5, "one line after each of the five columns");
        assert!(horizontal >= 1, "a line under the header row");
        assert_eq!(frame, 1);
    }

    /// Qt draws an unchecked table checkbox as a white box with a grey border,
    /// not a grey filled one: square, under its gradient's 240 top line, as
    /// silx's table shows.
    #[test]
    fn table_checkboxes_are_white_boxes() {
        let rects: Vec<_> = table_shapes()
            .into_iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r) if r.rect.width() < 20.0 && r.rect.height() < 20.0 => Some(r),
                _ => None,
            })
            .collect();
        let boxes: Vec<_> = rects
            .iter()
            .filter(|r| r.fill == egui::Color32::WHITE)
            .collect();
        assert_eq!(boxes.len(), 2, "the visible and the Edit checkbox");
        for b in boxes {
            assert_eq!(b.corner_radius, egui::CornerRadius::ZERO);
            let line = egui::Rect::from_min_size(
                b.rect.min + egui::vec2(1.0, 1.0),
                egui::vec2(b.rect.width() - 2.0, 1.0),
            );
            assert!(
                rects
                    .iter()
                    .any(|r| r.rect == line && r.fill == egui::Color32::from_gray(240)),
                "{b:?}"
            );
        }
    }

    /// The check indicators' outline over these window colours, measured on
    /// silx's ROI table, which the table takes from the panel fill.
    #[test]
    fn check_box_outline_follows_the_window_colour() {
        for (window, outline) in [(239, 188), (200, 157), (120, 94), (30, 24)] {
            let mut visuals = crate::widget::palette::fusion_visuals();
            visuals.panel_fill = egui::Color32::from_gray(window);
            let outlines: Vec<u8> = table_shapes_in(500.0, 1, &egui::Context::default(), visuals)
                .into_iter()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r)
                        if r.stroke.width > 0.0
                            && r.rect.width() == r.rect.height()
                            && r.rect.width() < 20.0 =>
                    {
                        Some(r.stroke.color.r())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(outlines, [outline; 2], "{window}");
        }
    }

    /// silx `_DeleteRegionOfInterestToolButton` is a `QToolButton` outside a
    /// toolbar, so Fusion frames it at rest.
    #[test]
    fn delete_button_is_framed() {
        let gradients = table_shapes()
            .into_iter()
            .filter(|s| {
                matches!(s, egui::Shape::Mesh(m)
                    if m.texture_id == egui::TextureId::default()
                        && m.calc_bounds().width() < 30.0
                        && m.calc_bounds().width() > 10.0)
            })
            .count();
        assert_eq!(gradients, 1);
    }
    /// The header strip: the plain-colour mesh at the viewport's top left.
    fn header_mesh(shapes: &[egui::Shape], viewport: egui::Rect) -> &egui::Mesh {
        shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Mesh(m)
                    if m.texture_id == egui::TextureId::default()
                        && m.calc_bounds().min == viewport.min
                        && m.calc_bounds().width() > 100.0 =>
                {
                    Some(&**m)
                }
                _ => None,
            })
            .expect("header strip")
    }

    /// The grey `mesh` fills the pixel `(x, y)` with, the last of its opaque
    /// single-colour triangles over the pixel's centre.
    fn mesh_pixel(mesh: &egui::Mesh, x: f32, y: f32) -> Option<u8> {
        let p = egui::pos2(x + 0.5, y + 0.5);
        mesh.indices.chunks(3).rev().find_map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize]);
            let side = |u: egui::Pos2, v: egui::Pos2| (v - u).x * (p - u).y - (v - u).y * (p - u).x;
            let sides = [side(a.pos, b.pos), side(b.pos, c.pos), side(c.pos, a.pos)];
            (sides.iter().all(|&s| s >= 0.0) || sides.iter().all(|&s| s <= 0.0))
                .then_some(a.color.r())
        })
    }

    /// The table's frame and viewport in `shapes`.
    fn table_viewport(shapes: &[egui::Shape]) -> egui::Rect {
        shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r)
                    if r.stroke.color == fusion_frame() && r.rect.width() > 100.0 =>
                {
                    Some(r.rect.shrink(FRAME_WIDTH))
                }
                _ => None,
            })
            .expect("table frame")
    }

    /// Fusion's `QHeaderView`, read offscreen on silx's ROI table in Noto Sans
    /// over window 239, top to bottom at a section's body, at the last pixel
    /// of the first section (the `(0, 0, 0, 40)` separator), the pixel before
    /// it (the contrast line) and the strip's last pixel, where the last
    /// section draws no separator.
    #[test]
    fn table_header_is_a_fusion_header_view() {
        const BODY_9: [u8; 21] = [
            251, 250, 249, 248, 248, 247, 246, 246, 245, 244, 241, 240, 240, 239, 238, 238, 237,
            237, 236, 230, 171,
        ];
        const CONTRAST_9: [u8; 21] = [
            251, 251, 250, 249, 249, 248, 247, 247, 246, 245, 243, 242, 242, 241, 240, 240, 239,
            239, 238, 233, 171,
        ];
        const SEPARATOR_9: [u8; 21] = [
            212, 211, 210, 209, 209, 208, 207, 207, 207, 206, 203, 202, 202, 202, 201, 201, 200,
            200, 199, 194, 171,
        ];
        const BODY_14: [u8; 30] = [
            251, 250, 249, 249, 249, 248, 248, 247, 247, 246, 246, 245, 245, 244, 244, 241, 240,
            240, 239, 239, 239, 238, 238, 238, 237, 237, 236, 233, 229, 171,
        ];
        const CONTRAST_14: [u8; 30] = [
            251, 251, 250, 250, 250, 249, 249, 248, 248, 247, 247, 246, 246, 245, 245, 243, 242,
            242, 241, 241, 241, 240, 240, 240, 239, 239, 238, 236, 232, 171,
        ];
        const SEPARATOR_14: [u8; 30] = [
            212, 211, 210, 210, 210, 209, 209, 208, 208, 207, 207, 207, 207, 206, 206, 203, 202,
            202, 202, 202, 202, 201, 201, 201, 200, 200, 199, 196, 193, 171,
        ];
        let cases = [
            (9.0, &BODY_9[..], &CONTRAST_9[..], &SEPARATOR_9[..]),
            (14.0, &BODY_14[..], &CONTRAST_14[..], &SEPARATOR_14[..]),
        ];
        for (pt, body, contrast, separator) in cases {
            let ctx = egui::Context::default();
            if with_noto_pt(&ctx, pt).is_none() {
                return;
            }
            let shapes = table_shapes_of(500.0, 1, &ctx);
            let viewport = table_viewport(&shapes);
            let header = header_mesh(&shapes, viewport);
            let column = |x: f32| -> Vec<u8> {
                (0..body.len())
                    .map(|y| {
                        mesh_pixel(header, viewport.min.x + x, viewport.min.y + y as f32)
                            .unwrap_or(0)
                    })
                    .collect()
            };
            assert_eq!(header.calc_bounds().height(), body.len() as f32, "{pt} pt");
            assert_eq!(column(100.0), body, "{pt} pt: body");
            assert_eq!(column(98.0), contrast, "{pt} pt: contrast line");
            assert_eq!(column(99.0), separator, "{pt} pt: separator");
            assert_eq!(
                column(viewport.width() - 1.0),
                body,
                "{pt} pt: last section"
            );
        }
    }
    /// silx `RegionOfInterestTableWidget` sections in Noto Sans 9 pt: Label
    /// Interactive (100 px), Edit and the delete column sized to their content
    /// (38 px measured), Kind to its text, Coordinates stretched over what is
    /// left.
    #[test]
    fn table_columns_have_the_silx_widths() {
        let ctx = egui::Context::default();
        if with_noto_pt(&ctx, 9.0).is_none() {
            return;
        }
        let shapes = table_shapes_of(306.0, 1, &ctx);
        let xs: Vec<f32> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == fusion_grid() && points[0].x == points[1].x =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect();
        assert_eq!(xs.len(), 5);
        let frame = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r) if r.rect.width() > 100.0 && r.stroke.width > 0.0 => {
                    Some(r.rect)
                }
                _ => None,
            })
            .unwrap();
        // A section ends after its grid line, the pixel centred on `xs[i]`.
        let viewport = frame.shrink(FRAME_WIDTH);
        let label = xs[0] + 0.5 - viewport.min.x;
        let edit = xs[1] - xs[0];
        let kind = xs[2] - xs[1];
        let coordinates = xs[3] - xs[2];
        let delete = xs[4] - xs[3];
        assert_eq!(
            (label.round(), edit.round(), delete.round()),
            (100.0, 38.0, 38.0)
        );
        assert!((40.0..90.0).contains(&kind), "{kind}");
        assert!(
            coordinates < 120.0,
            "Coordinates takes what is left: {coordinates}"
        );
    }

    /// Kind (`ResizeToContents`) is never narrower than the header's
    /// `minimumSectionSize`, `QFontMetrics::maxWidth` between two
    /// `PM_HeaderMargin`s: an "Arc" row's 26 px hint at 9 pt gets 38 px. Qt's
    /// Noto Sans sections at 7, 9, 11 and 14 pt are 30, 38, 47 and 58 px.
    #[test]
    fn kind_section_is_at_least_the_header_minimum() {
        use crate::test_util::HeadlessRun;
        let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
            eprintln!("Noto Sans is not installed; skipped");
            return;
        };
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_owned(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        ctx.set_fonts(defs);
        let rows = [RoiTableRow {
            visible: true,
            name: String::new(),
            editable: false,
            kind: "Arc".into(),
            coordinates: String::new(),
        }];
        for (pt, section) in [(7.0, 30.0), (9.0, 38.0), (11.0, 47.0), (14.0, 58.0)] {
            ctx.all_styles_mut(|s| {
                s.text_styles.insert(
                    egui::TextStyle::Body,
                    egui::FontId::proportional(pt * 96.0 / 72.0),
                );
            });
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let kind = RegionOfInterestTableWidget::section_widths(ui, &rows, 500.0, false)[2];
                assert_eq!(kind, section - GRID_LINE_WIDTH, "{pt} pt");
            });
        }
    }

    /// Edit and delete (`ResizeToContents`) are never narrower than the
    /// header's `minimumSectionSize`, and a row's section never shorter than
    /// the vertical one (`qheaderview.cpp:1632`, `4037`). Read offscreen on
    /// silx's ROI table in Noto Sans from 6 to 20 pt: Edit 27, 30, 38, 47, 58
    /// and 81 px; delete the same but at 6 pt, where its cell widget's 28 px
    /// hint and the grid line make 29; rows 30 px but at 20 pt, 41.
    #[test]
    fn button_and_row_sections_are_at_least_the_header_minimum() {
        use crate::test_util::HeadlessRun;
        let rows = [RoiTableRow {
            visible: true,
            name: String::new(),
            editable: false,
            kind: "Rectangle".into(),
            coordinates: String::new(),
        }];
        for (pt, edit, delete, row) in [
            (6.0, 27.0, 29.0, 30.0),
            (7.0, 30.0, 30.0, 30.0),
            (9.0, 38.0, 38.0, 30.0),
            (11.0, 47.0, 47.0, 30.0),
            (14.0, 58.0, 58.0, 30.0),
            (20.0, 81.0, 81.0, 41.0),
        ] {
            let ctx = egui::Context::default();
            if with_noto_pt(&ctx, pt).is_none() {
                return;
            }
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let widths = RegionOfInterestTableWidget::section_widths(ui, &rows, 500.0, false);
                assert_eq!(
                    (widths[1], widths[4], row_section(ui)),
                    (edit - GRID_LINE_WIDTH, delete - GRID_LINE_WIDTH, row),
                    "{pt} pt"
                );
            });
        }
    }

    /// Qt draws the header and item text at the whole ppem their sections
    /// are measured at: an 11 pt (14.67 px) Body draws at
    /// [`qt_font_metrics::text_font`]'s size.
    #[test]
    fn the_header_and_items_draw_at_the_whole_ppem() {
        let ctx = egui::Context::default();
        crate::widget::mask_tools::panel_hint_tests::set_body_pt(&ctx, 11.0);
        let _ = table_shapes_of(500.0, 1, &ctx);
        let body = egui::TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
        let drawn = qt_font_metrics::text_font(&ctx, &body);
        assert_ne!(drawn.size, body.size, "Body must be a fractional ppem here");
        let sizes: Vec<(String, f32)> = table_shapes_of(500.0, 1, &ctx)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(t) => Some(
                    t.galley
                        .job
                        .sections
                        .clone()
                        .into_iter()
                        .map(move |s| (t.galley.text().to_owned(), s.format.font_id.size)),
                ),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(sizes.len() >= 5, "{sizes:?}");
        assert!(
            sizes.iter().all(|(_, size)| *size == drawn.size),
            "{sizes:?}"
        );
    }

    /// The `QHeaderView` section is the host font's `QFontMetrics` height
    /// between two `PM_HeaderMargin`s, its bottom line on its last pixel, and
    /// its text sits `PM_HeaderMargin` below its top; each row below is a
    /// `PM_HeaderDefaultSectionSizeVertical` section with the grid line on its
    /// last pixel and the delete button centred in silx's cell widget, 3 px
    /// below the row's top. Read offscreen on silx's ROI table in Noto Sans:
    /// 9 pt (`QFontMetrics` height 17) has a 21 px header, "Kind" on the
    /// baseline 15 px below its top and the button 7 px into its 38 px
    /// section; 14 pt (height 26) has 30 px, 22 px and 17 px into 58 px.
    #[test]
    fn table_header_and_rows_are_qt_sections_in_the_host_font() {
        for (pt, header_height, baseline_below, button_in) in
            [(9.0, 21.0, 15.0, 7.0), (14.0, 30.0, 22.0, 17.0)]
        {
            let ctx = egui::Context::default();
            if with_noto_pt(&ctx, pt).is_none() {
                return;
            }
            let shapes = table_shapes_of(500.0, 2, &ctx);
            let lines = |color: egui::Color32| {
                shapes.iter().filter_map(move |s| match s {
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.color.r().abs_diff(color.r()) <= 2 =>
                    {
                        Some(*points)
                    }
                    _ => None,
                })
            };
            let viewport = table_viewport(&shapes);
            let header_strip = header_mesh(&shapes, viewport);
            let header = header_strip.calc_bounds();
            assert_eq!(header.height(), header_height, "{pt} pt");
            let baseline = shapes
                .iter()
                .find_map(|s| match s {
                    egui::Shape::Text(t) if t.galley.text() == "Kind" => {
                        let row = t.galley.rows.first()?;
                        Some(t.pos.y + row.pos.y + row.row.glyphs.first()?.pos.y)
                    }
                    _ => None,
                })
                .expect("Kind header text");
            assert_eq!(baseline, header.min.y + baseline_below, "{pt} pt");
            let rows_start = header.max.y;
            for x in [viewport.min.x, viewport.center().x, viewport.max.x - 1.0] {
                assert_eq!(
                    mesh_pixel(header_strip, x, rows_start - 1.0),
                    Some(171),
                    "{pt} pt: the header's bottom line at {x}"
                );
            }
            let ends = [rows_start + ROW_SECTION, rows_start + 2.0 * ROW_SECTION];
            let row_lines: Vec<f32> = lines(fusion_grid())
                .filter(|p| p[0].y == p[1].y)
                .map(|p| p[0].y)
                .collect();
            assert_eq!(
                row_lines,
                ends.map(|end| end - GRID_LINE_WIDTH / 2.0),
                "{pt} pt"
            );
            for p in lines(fusion_grid()).filter(|p| p[0].x == p[1].x) {
                assert_eq!((p[0].y, p[1].y), (rows_start, ends[1]), "{pt} pt");
            }
            let mut buttons: Vec<egui::Rect> = shapes
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::Mesh(m) if m.texture_id == egui::TextureId::default() => {
                        Some(m.calc_bounds())
                    }
                    _ => None,
                })
                .filter(|b| (10.0..30.0).contains(&b.width()))
                .collect();
            buttons.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
            assert_eq!(buttons.len(), 2, "{pt} pt");
            let mut columns: Vec<f32> = lines(fusion_grid())
                .filter(|p| p[0].x == p[1].x)
                .map(|p| p[0].x + GRID_LINE_WIDTH / 2.0)
                .collect();
            columns.sort_by(f32::total_cmp);
            let delete_section = columns[columns.len() - 2];
            for (gradient, start) in buttons.iter().zip([rows_start, ends[0]]) {
                // The gradient fills the button inside its 1 px outline.
                let button = gradient.expand(1.0);
                assert_eq!(
                    button.size(),
                    icons::tool_button_size(icons::FRAMED_ICON_PX),
                    "{pt} pt"
                );
                assert_eq!(
                    button.min - egui::pos2(delete_section, start),
                    egui::vec2(button_in, 3.0),
                    "{pt} pt"
                );
            }
            // silx's Label and Edit check indicators: 14 px, at (3, 7) in
            // their sections.
            let mut boxes: Vec<egui::Rect> = shapes
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r)
                        if r.fill == egui::Color32::WHITE && r.rect.width() < 20.0 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .collect();
            boxes.sort_by(|a, b| (a.min.y, a.min.x).partial_cmp(&(b.min.y, b.min.x)).unwrap());
            let check = |section: f32, start: f32| {
                egui::Rect::from_min_size(
                    egui::pos2(section, start) + egui::vec2(3.0, 7.0),
                    egui::Vec2::splat(14.0),
                )
            };
            assert_eq!(
                boxes,
                [
                    check(viewport.min.x, rows_start),
                    check(columns[0], rows_start),
                    check(viewport.min.x, ends[0]),
                    check(columns[0], ends[0]),
                ],
                "{pt} pt"
            );
        }
    }

    /// silx's Label item shows the ROI's name (roi.py:1428), so an unnamed
    /// ROI's cell shows no text.
    #[test]
    fn an_unnamed_rois_label_cell_is_empty() {
        use crate::test_util::HeadlessRun;
        let mut plot = test_plot();
        for name in ["box", ""] {
            let i = plot.add_roi(Roi::Rect {
                x: (1.0, 4.0),
                y: (2.0, 3.0),
            });
            plot.set_roi_name(i, name);
        }
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 300.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_headless(input, |ui| RegionOfInterestTableWidget::ui(ui, &mut plot));
        let texts: Vec<String> = qt_font_metrics::drawn_text_sizes(&out)
            .into_iter()
            .map(|(t, _)| t)
            .filter(|t| !t.is_empty())
            .collect();
        let coords = "Origin: 1.000000 2.000000; Width: 3.000000; Height: 1.000000";
        assert_eq!(
            texts,
            [
                "Label",
                "Edit",
                "Kind",
                "Coordinates",
                "box",
                "Rectangle",
                coords,
                "Rectangle",
                coords
            ]
        );
    }

    /// Qt draws a header's text `PM_HeaderMargin` into its section and an
    /// item's text `PM_FocusFrameHMargin + 1` into its cell's display rect,
    /// which for a checkable item starts after the indicator's column; Kind's
    /// section is its widest item's text between those margins plus the grid
    /// line (silx: sections at 0, 100, 138, 201 and text at 2, 23, 141, 204
    /// past the viewport's left edge).
    #[test]
    fn table_text_sits_at_the_qt_margins() {
        let shapes = table_shapes_of(500.0, 1, &egui::Context::default());
        let viewport = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r)
                    if r.stroke.color == fusion_frame() && r.rect.width() > 100.0 =>
                {
                    Some(r.rect.shrink(FRAME_WIDTH))
                }
                _ => None,
            })
            .expect("table frame");
        let mut sections: Vec<f32> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == fusion_grid() && points[0].x == points[1].x =>
                {
                    Some(points[0].x + GRID_LINE_WIDTH / 2.0)
                }
                _ => None,
            })
            .collect();
        sections.sort_by(f32::total_cmp);
        sections.insert(0, viewport.min.x);
        let text = |needle: &str| {
            shapes
                .iter()
                .find_map(|s| match s {
                    egui::Shape::Text(t) if t.galley.text().starts_with(needle) => {
                        Some((t.pos.x + t.galley.rows.first()?.pos.x, t.galley.size().x))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{needle} text"))
        };
        for (i, header) in ["Label", "Edit", "Kind", "Coordinates"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(text(header).0, sections[i] + HEADER_MARGIN, "{header}");
        }
        assert_eq!(text("roi").0, sections[0] + CHECK_COLUMN + ITEM_TEXT_MARGIN);
        let (kind, kind_width) = text("Rectangle");
        assert_eq!(kind, sections[2] + ITEM_TEXT_MARGIN);
        assert_eq!(text("Origin").0, sections[3] + ITEM_TEXT_MARGIN);
        assert_eq!(
            sections[3] - sections[2],
            kind_width.ceil() + 2.0 * ITEM_TEXT_MARGIN + GRID_LINE_WIDTH
        );
    }

    /// `QStyle::alignedRect` halves the cell and the line apart, so a cell
    /// one pixel taller than its line puts the spare pixel above an odd line
    /// (an even cell) and below an even one.
    #[test]
    fn item_text_puts_an_even_cells_spare_pixel_above_an_odd_line() {
        let mut parities = [false; 2];
        for px in [10.0_f32, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0] {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|s| {
                s.text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(px));
            });
            let mut want = 0.0;
            let mut display = egui::Rect::NOTHING;
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                let line = qt_font_metrics::height(ui.ctx(), &font);
                let odd = line % 2.0 == 1.0;
                parities[usize::from(odd)] = true;
                let (ascent, _) = font_metrics(ui.ctx(), &font);
                want = if odd { 1.0 } else { 0.0 } + ascent;
                display =
                    egui::Rect::from_min_size(egui::pos2(5.0, 7.0), egui::vec2(200.0, line + 1.0));
                item_text(ui, display, "Rectangle", egui::Sense::hover(), false);
            });
            let baseline = out
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) => {
                        let row = t.galley.rows.first()?;
                        Some(t.pos.y + row.pos.y + row.row.glyphs.first()?.pos.y)
                    }
                    _ => None,
                })
                .expect("item text");
            assert_eq!(baseline - display.min.y, want, "{px} px");
        }
        assert_eq!(parities, [true, true], "both line parities");
    }

    /// Qt centres an item's text line, `QFontMetrics::height` high, in its
    /// cell by integer division and draws it with its baseline the ascent
    /// below the line's top (silx: baselines 19 px into the 29 px cells).
    /// Centring the galley instead puts the baseline a pixel off at 11 and
    /// 18 px.
    #[test]
    fn item_text_baseline_is_the_qt_centred_line_ascent() {
        for body in [
            None,
            Some(egui::FontId::proportional(11.0)),
            Some(egui::FontId::monospace(18.0)),
        ] {
            let ctx = egui::Context::default();
            if let Some(font) = &body {
                ctx.all_styles_mut(|s| {
                    s.text_styles.insert(egui::TextStyle::Body, font.clone());
                });
            }
            let shapes = table_shapes_of(500.0, 1, &ctx);
            let font = egui::TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
            let (ascent, _) = font_metrics(&ctx, &font);
            let height = qt_font_metrics::height(&ctx, &font);
            let header = shapes
                .iter()
                .find_map(|s| match s {
                    egui::Shape::Mesh(m)
                        if m.texture_id == egui::TextureId::default()
                            && m.calc_bounds().width() > 100.0 =>
                    {
                        Some(m.calc_bounds())
                    }
                    _ => None,
                })
                .expect("header section");
            let cell = ROW_SECTION - GRID_LINE_WIDTH;
            let expected =
                header.max.y + qt_font_metrics::aligned_rect_offset(cell, height) + ascent;
            for needle in ["roi", "Rectangle", "Origin"] {
                let baseline = shapes
                    .iter()
                    .find_map(|s| match s {
                        egui::Shape::Text(t) if t.galley.text().starts_with(needle) => {
                            let row = t.galley.rows.first()?;
                            Some(t.pos.y + row.pos.y + row.row.glyphs.first()?.pos.y)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{needle} text"));
                assert_eq!(baseline, expected, "{needle} {font:?}");
            }
        }
    }

    /// QTableView's wordWrap is on by default, so Qt wraps item text at word
    /// boundaries and, with no room in the cell for a second line, ends the
    /// first line with "…" (silx: 'Origin: …' in the 59 px Coordinates text).
    #[test]
    fn item_text_elides_at_a_word_boundary() {
        let ctx = egui::Context::default();
        if with_noto_pt(&ctx, 9.0).is_none() {
            return;
        }
        let shapes = table_shapes_of(320.0, 1, &ctx);
        let shown = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Text(t) if t.galley.text().starts_with("Origin") => Some(
                    t.galley
                        .rows
                        .iter()
                        .flat_map(|row| row.row.glyphs.iter().map(|g| g.chr))
                        .collect::<String>(),
                ),
                _ => None,
            })
            .expect("coordinates text");
        let kept = shown
            .strip_suffix('…')
            .unwrap_or_else(|| panic!("{shown:?} is not elided"));
        assert!(kept.ends_with(' '), "{shown:?}");
    }

    /// Qt clips a header's overflowing text to its label rect, the section
    /// less `PM_HeaderMargin` on each side, so the section's grid line stays
    /// clear (silx: 'Coordinates' shows as 'Coordinate' in its 66 px
    /// section).
    #[test]
    fn header_text_is_clipped_to_the_qt_label_rect() {
        let shapes = table_clipped_shapes_in(
            310.0,
            1,
            &egui::Context::default(),
            crate::widget::palette::fusion_visuals(),
        );
        let (clip, width) = shapes
            .iter()
            .find_map(|(clip, s)| match s {
                egui::Shape::Text(t) if t.galley.text() == "Coordinates" => {
                    Some((*clip, t.galley.size().x))
                }
                _ => None,
            })
            .expect("Coordinates header");
        let mut sections: Vec<f32> = shapes
            .iter()
            .filter_map(|(_, s)| match s {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == fusion_grid() && points[0].x == points[1].x =>
                {
                    Some(points[0].x + GRID_LINE_WIDTH / 2.0)
                }
                _ => None,
            })
            .collect();
        sections.sort_by(f32::total_cmp);
        sections.dedup();
        let end = sections[3];
        assert!(width > clip.width(), "{clip:?} {width}");
        assert_eq!(clip.max.x, end - HEADER_MARGIN, "{sections:?}");
    }

    #[test]
    fn delete_button_removes_its_roi() {
        use egui_kittest::kittest::Queryable;
        let mut plot = test_plot();
        plot.add_roi(rect_roi());
        let app = std::rc::Rc::new(std::cell::RefCell::new(plot));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 200.0))
            .build_ui(move |ui| RegionOfInterestTableWidget::ui(ui, &mut app_ui.borrow_mut()));
        h.run();
        h.get_by_label("Remove this ROI").click();
        h.run();
        assert_eq!(app.borrow().rois().len(), 0);
    }

    /// A click on the Label or Edit check indicator toggles its ROI's
    /// visibility or editability, and the indicator is what takes the click.
    #[test]
    fn check_indicators_toggle_visible_and_editable() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut plot = test_plot();
        plot.add_roi(rect_roi());
        let (visible, editable) = (plot.rois()[0].visible, plot.rois()[0].editable);
        let app = std::rc::Rc::new(std::cell::RefCell::new(plot));
        let app_ui = app.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(420.0, 200.0))
            .build_ui(move |ui| RegionOfInterestTableWidget::ui(ui, &mut app_ui.borrow_mut()));
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let painted: Vec<egui::Rect> = h
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(r) if r.fill == egui::Color32::WHITE && r.rect.width() < 20.0 => {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(painted.len(), 2);
        let bounds = |n: egui_kittest::Node<'_>| {
            let b = n.accesskit_node().raw_bounds().unwrap();
            egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
        };
        let boxes: Vec<egui::Rect> = h
            .get_all_by_role(egui::accesskit::Role::CheckBox)
            .map(bounds)
            .collect();
        assert_eq!(boxes, painted);
        for (i, toggled) in [(0, visible), (1, editable)] {
            h.get_all_by_role(egui::accesskit::Role::CheckBox)
                .nth(i)
                .unwrap()
                .click();
            h.run();
            let state = app.borrow().rois()[0].clone();
            assert_eq!([state.visible, state.editable][i], !toggled, "checkbox {i}");
        }
    }

    /// `QTableView` draws its grid in the viewport, under the header: the
    /// header's bottom line runs unbroken across the sections and the column
    /// lines start on the pixel row below it.
    #[test]
    fn column_lines_start_under_the_header_line() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = PlotWidget::new(&rs, 0);
        plot.add_roi(rect_roi());
        let size = egui::vec2(400.0, 120.0);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(size)
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| RegionOfInterestTableWidget::ui(ui, &mut plot));
        harness
            .ctx
            .set_visuals(crate::widget::palette::fusion_visuals());
        harness.run();
        let image = harness.render().unwrap();
        let gray = |x: u32, y: u32| image.get_pixel(x, y).0[0];
        // The harness frames the ui with an 8 px margin; the table's frame
        // is the ui's first pixel column and row.
        let viewport = 9..(size.x as u32 - 9);
        let rule_color = icons::scaled(
            crate::widget::palette::fusion_visuals().panel_fill,
            100,
            140,
        )
        .r();
        let rule = (9..size.y as u32)
            .find(|&y| gray(viewport.start, y) == rule_color)
            .expect("header bottom line");
        let broken: Vec<_> = viewport
            .clone()
            .filter(|&x| gray(x, rule).abs_diff(rule_color) > 2)
            .collect();
        assert_eq!(broken, [], "header bottom line {rule}");
        let columns = viewport.filter(|&x| gray(x, rule + 1) < 250).count();
        assert_eq!(columns, RegionOfInterestTableWidget::HEADERS.len());
    }

    /// silx's table leaves `alternatingRowColors` off, so every row lies on
    /// the white (`QPalette::Base`) viewport.
    #[test]
    fn table_rows_lie_on_the_white_viewport() {
        let shapes = table_shapes_of(500.0, 3, &egui::Context::default());
        let header = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Mesh(m)
                    if m.texture_id == egui::TextureId::default()
                        && m.calc_bounds().width() > 100.0 =>
                {
                    Some(m.calc_bounds())
                }
                _ => None,
            })
            .expect("header section");
        let rows = header.with_min_y(header.max.y).with_max_y(f32::INFINITY);
        let fills: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r)
                    // Wider than a check indicator, whose gradient's top
                    // line (240) silx's table shows too.
                    if r.fill.a() > 0
                        && r.fill != egui::Color32::WHITE
                        && r.rect.width() > 20.0
                        && r.rect.intersects(rows) =>
                {
                    Some((r.rect, r.fill))
                }
                _ => None,
            })
            .collect();
        assert_eq!(fills, [], "fills over the rows");
    }

    /// silx's ROI dock is 325 px wide (`plotInteractiveImageROI.py` in a
    /// 1000 x 620 window), its creation toolbar's width plus the layout
    /// margins: its `QTableView` keeps every section at its header width and
    /// fits by eliding the Coordinates text and clipping its header, so the
    /// table never outgrows the dock.
    #[test]
    fn the_silx_dock_fits_the_table_by_eliding_the_coordinates() {
        const WIDTH: f32 = 325.0;
        let mut plot = test_plot();
        let i = plot.add_roi(Roi::Rect {
            x: (20.0, 60.0),
            y: (20.0, 50.0),
        });
        plot.set_roi_name(i, "Initial ROI");
        let ctx = egui::Context::default();
        if with_noto_pt(&ctx, 9.0).is_none() {
            return;
        }
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, 300.0),
            )),
            ..Default::default()
        };
        let (mut shapes, mut used) = (Vec::new(), egui::Rect::NOTHING);
        // The grid settles its columns over the first frames.
        for _ in 0..3 {
            let mut out = ctx.run_ui(input(), |ui| {
                plot.show_roi_manager(ui);
                used = ui.min_rect();
            });
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        assert!(used.width() <= WIDTH, "the panel needs {used:?}");
        let mut flat = Vec::new();
        fn flatten(clip: egui::Rect, shape: egui::Shape, out: &mut Vec<(egui::Rect, egui::Shape)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(clip, s, out)),
                other => out.push((clip, other)),
            }
        }
        for clipped in shapes {
            flatten(clipped.clip_rect, clipped.shape, &mut flat);
        }
        let frame = flat
            .iter()
            .find_map(|(_, s)| match s {
                egui::Shape::Rect(r)
                    if r.stroke.width > 0.0 && r.stroke.color == fusion_frame() =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .unwrap();
        assert!(
            frame.min.x >= 0.0 && frame.max.x <= WIDTH,
            "table frame {frame:?}"
        );
        let xs: Vec<f32> = flat
            .iter()
            .filter_map(|(_, s)| match s {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == fusion_grid() && points[0].x == points[1].x =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect();
        assert_eq!(xs.len(), 5);
        // A section ends after its grid line, the pixel centred on `xs[i]`.
        let viewport = frame.shrink(FRAME_WIDTH);
        let (label, edit, delete) = (xs[0] + 0.5 - viewport.min.x, xs[1] - xs[0], xs[4] - xs[3]);
        assert_eq!(
            (label.round(), edit.round(), delete.round()),
            (100.0, 38.0, 38.0)
        );
        let text = |needle: &str| {
            flat.iter()
                .find_map(|(clip, s)| match s {
                    egui::Shape::Text(t) if t.galley.text().starts_with(needle) => {
                        Some((*clip, t.clone()))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let (_, origin) = text("Origin");
        assert!(origin.galley.elided, "the coordinates are elided");
        assert!(
            origin.visual_bounding_rect().max.x <= xs[3],
            "{:?}",
            origin.visual_bounding_rect()
        );
        let (clip, _) = text("Coordinates");
        assert!(
            clip.max.x <= xs[3] + 1.0,
            "header clipped at its section: {clip:?}"
        );
    }
    /// Every creation action carries a silx `ROI_CLASSES` icon (roi.py:373-386),
    /// never the `add-shape-unknown` fallback.
    #[test]
    fn every_create_kind_has_a_silx_class_icon() {
        for kind in CREATE_ROI_KINDS {
            assert_ne!(
                CreateRoiModeAction::new(kind).icon_name(),
                "add-shape-unknown",
                "{kind:?}"
            );
        }
    }

    /// `manager`'s [`RoiManagerWidget::panel`], with `roi` current, in a host
    /// of silx's dock content size; rects are relative to the host's top-left
    /// corner.
    struct DockGeometry {
        host: egui::Rect,
        toolbar_buttons: Vec<egui::Rect>,
        mode_combo: Option<egui::Rect>,
        frame: egui::Rect,
        clear_all: Option<egui::Rect>,
    }

    /// silx's dock content `QWidget` in a 1000 x 620 window.
    const SILX_DOCK: egui::Vec2 = egui::vec2(325.0, 562.0);

    fn dock_geometry(manager: RoiManagerWidget, roi: Roi) -> DockGeometry {
        dock_geometry_at(manager, roi, SILX_DOCK)
    }

    /// [`dock_geometry`] in a host of `size`.
    fn dock_geometry_at(mut manager: RoiManagerWidget, roi: Roi, size: egui::Vec2) -> DockGeometry {
        use egui_kittest::kittest::{NodeT, Queryable};
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = PlotWidget::new(&rs, 0);
        let i = plot.add_roi(roi);
        plot.set_current_roi(Some(i));
        let host = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let host_ui = host.clone();
        // The harness frames the ui with an 8 px outer margin.
        let mut harness = egui_kittest::Harness::builder()
            .with_size(size + egui::vec2(16.0, 16.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                host_ui.set(ui.max_rect());
                manager.panel(ui, &mut plot, false);
            });
        harness.run();
        let host = host.get();
        let at = |r: egui::Rect| r.translate(-host.min.to_vec2());
        let bounds = |n: egui_kittest::Node<'_>| {
            let b = n.accesskit_node().raw_bounds().unwrap();
            at(egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            ))
        };
        let header = bounds(harness.get_by_label("Label"));
        let mut toolbar_buttons: Vec<_> = harness
            .get_all_by_role(egui::accesskit::Role::Button)
            .map(bounds)
            .filter(|r| r.max.y < header.min.y)
            .collect();
        toolbar_buttons.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
        let mode_combo = harness
            .query_all_by_role(egui::accesskit::Role::ComboBox)
            .map(bounds)
            .find(|r| r.max.y < header.min.y);
        let clear_all = harness.query_by_label("Clear all").map(bounds);
        fn flatten(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| flatten(s, out)),
                other => out.push(other.clone()),
            }
        }
        let mut flat = Vec::new();
        for clipped in &harness.output().shapes {
            flatten(&clipped.shape, &mut flat);
        }
        let frame = frame_color(harness.ctx.global_style().visuals.panel_fill);
        let frame = flat
            .iter()
            .find_map(|s| match s {
                egui::Shape::Rect(r) if r.stroke.color == frame && r.rect.width() > 100.0 => {
                    Some(at(r.rect))
                }
                _ => None,
            })
            .expect("table frame");
        DockGeometry {
            host: at(host),
            toolbar_buttons,
            mode_combo,
            frame,
            clear_all,
        }
    }

    /// The dock content's `QVBoxLayout` keeps Fusion's 9 px child-widget
    /// margins: silx's table frame ends 9 px inside the dock's sides and
    /// bottom.
    #[test]
    fn panel_content_has_the_layout_margins() {
        let g = dock_geometry(RoiManagerWidget::new(), rect_roi());
        let margin = f32::from(LAYOUT_MARGIN);
        assert_eq!(g.host.size(), SILX_DOCK);
        assert_eq!(g.frame.min.x, margin, "{:?}", g.frame);
        assert_eq!(g.frame.max.x, g.host.max.x - margin, "{:?}", g.frame);
        assert_eq!(g.frame.max.y, g.host.max.y - margin, "{:?}", g.frame);
    }

    /// silx's creation `QToolBar`: its 24 x 23 buttons start inside the
    /// toolbar margins (2 + 2 px) within the layout margins, one
    /// `PM_ToolBarItemSpacing` apart.
    #[test]
    fn creation_toolbar_has_the_qtoolbar_margins_and_spacing() {
        let g = dock_geometry(RoiManagerWidget::new(), rect_roi());
        let inset = f32::from(LAYOUT_MARGIN + TOOLBAR_MARGIN);
        assert_eq!(g.toolbar_buttons.len(), CREATE_ROI_KINDS.len());
        assert_eq!(g.toolbar_buttons[0].min, egui::pos2(inset, inset));
        for (i, r) in g.toolbar_buttons.iter().enumerate() {
            assert_eq!(r.size(), egui::vec2(24.0, 23.0), "{i}");
            assert_eq!(
                r.min.x - g.toolbar_buttons[0].min.x,
                (r.width() + TOOLBAR_SPACING) * i as f32,
                "{i}"
            );
        }
    }

    /// `QToolBarLayout` makes a toolbar its tallest item, at least
    /// `PM_ToolBarHandleExtent`, plus its margins: silx's empty mode-selector
    /// toolbar is 17 px, its creation toolbar of 24 x 23 buttons 31 px and a
    /// toolbar holding a 25 px combo box 33 px, each item at the top margin.
    #[test]
    fn tool_bar_is_its_tallest_item_plus_the_margins() {
        let bars = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let bars_ui = bars.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            let mut bars = bars_ui.borrow_mut();
            bars.clear();
            for item in [
                None,
                Some(egui::vec2(24.0, 23.0)),
                Some(egui::vec2(40.0, 25.0)),
            ] {
                let inner = ui.scope(|ui| {
                    tool_bar(ui, |ui| {
                        item.map(|size| ui.allocate_exact_size(size, egui::Sense::hover()).0)
                    })
                });
                bars.push((inner.response.rect, inner.inner));
            }
        });
        harness.run();
        let margin = f32::from(TOOLBAR_MARGIN);
        let bars = bars.borrow();
        let heights: Vec<f32> = bars.iter().map(|(bar, _)| bar.height()).collect();
        assert_eq!(heights, [17.0, 31.0, 33.0]);
        assert_eq!(heights[0], TOOLBAR_HANDLE_EXTENT + 2.0 * margin);
        for (bar, item) in bars.iter().skip(1) {
            let item = item.unwrap();
            assert_eq!(
                item.min - bar.min,
                egui::vec2(margin, margin),
                "{bar:?} {item:?}"
            );
        }
    }

    fn rect_roi() -> Roi {
        Roi::Rect {
            x: (1.0, 4.0),
            y: (2.0, 3.0),
        }
    }

    /// silx's dock content `QVBoxLayout` stacks the creation toolbar, the
    /// mode-selector toolbar, the table and (in rsplot) "Clear all"
    /// `PM_LayoutVerticalSpacing` apart; an arc ROI shows the mode combo.
    #[test]
    fn panel_stacks_its_items_with_the_layout_spacing() {
        let g = dock_geometry(
            RoiManagerWidget::new().with_clear_all(true),
            Roi::Arc(ArcGeometry::Circle {
                center: (0.0, 0.0),
                radius: 1.0,
                weight: 0.5,
                start_angle: 0.0,
                end_angle: 1.0,
            }),
        );
        let margin = f32::from(TOOLBAR_MARGIN);
        let combo = g.mode_combo.expect("mode combo");
        let clear_all = g.clear_all.expect("Clear all");
        let creation_bottom = g.toolbar_buttons[0].max.y + margin;
        assert_eq!(combo.min.y, creation_bottom + LAYOUT_SPACING + margin);
        assert_eq!(g.frame.min.y, combo.max.y + margin + LAYOUT_SPACING);
        assert_eq!(clear_all.min.y, g.frame.max.y + LAYOUT_SPACING);
        // A rectangle has one mode, so its mode-selector toolbar is empty and
        // the table starts where silx's does, 69 px into the dock content.
        let g = dock_geometry(RoiManagerWidget::new(), rect_roi());
        let empty = TOOLBAR_HANDLE_EXTENT + 2.0 * margin;
        let creation_bottom = g.toolbar_buttons[0].max.y + margin;
        assert_eq!(
            g.frame.min.y,
            creation_bottom + LAYOUT_SPACING + empty + LAYOUT_SPACING
        );
        assert_eq!(g.frame.min.y, 69.0);
    }

    /// silx's dock content hint, 325 x 270: the creation toolbar's 24 x 23
    /// buttons `PM_ToolBarItemSpacing` apart inside its margins (307 wide),
    /// the empty mode-selector toolbar and the table's 256 x 192, stacked
    /// inside the layout margins. At the hint the toolbar fills the width and
    /// the table gets its hint height.
    #[test]
    fn size_hint_is_the_layout_of_the_items_hints() {
        let manager = RoiManagerWidget::new();
        let hint = manager.size_hint();
        let margin = f32::from(LAYOUT_MARGIN);
        let buttons = CREATE_ROI_KINDS.len() as f32;
        let toolbar =
            buttons * 24.0 + (buttons - 1.0) * TOOLBAR_SPACING + 2.0 * f32::from(TOOLBAR_MARGIN);
        assert_eq!(toolbar, 307.0);
        assert_eq!(hint.x, toolbar + 2.0 * margin);
        assert_eq!(hint, egui::vec2(325.0, 270.0));

        let g = dock_geometry_at(manager, rect_roi(), hint);
        let last = g.toolbar_buttons.last().expect("creation buttons");
        assert_eq!(
            last.max.x + f32::from(TOOLBAR_MARGIN) + margin,
            hint.x,
            "{last:?}"
        );
        assert_eq!(
            g.frame.size(),
            egui::vec2(toolbar, RegionOfInterestTableWidget::SIZE_HINT.y)
        );
    }
}
