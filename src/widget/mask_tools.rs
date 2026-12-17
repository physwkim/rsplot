use crate::widget::palette::FusionEnabled;
use std::io::{self, Read, Write};

use crate::widget::detached::{Modal, blocked_by_modal, exec_message_box};
use crate::widget::form::{
    DoubleValidator, LineEditSpec, QT_LAYOUT_SPACING, SpinSpec, committed_line_edit,
    float_edit_value, group_box, group_box_frame_top, group_box_hint_height, spin_box,
    spin_box_by_width,
};
use crate::widget::fusion_slider::FusionSlider;
use crate::widget::icons;
use crate::widget::stats_widget::python_repr_float;
use egui::Color32;

use crate::core::colormap::Colormap;
use crate::core::scatter_viz::min_max_with_inf;

use crate::core::backend::{ImageSpec, ItemHandle};
use crate::widget::high_level::Plot2D;
use crate::widget::interaction::{
    DrawEvent, DrawMode, DrawParams, DrawState, FillMode, SelectionStyle,
};
use crate::widget::plot_widget::{
    PlotResponse, feed_draw_state, paint_draw_preview, preview_outline_shapes, take_close_polygon,
};

/// Drawing tools mirroring silx `_BaseMaskToolsWidget` draw modes
/// (rectangle, ellipse, polygon, pencil).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskTool {
    None,
    Pencil,
    Rectangle,
    Polygon,
    Ellipse,
}

impl MaskTool {
    /// The on-plot [`DrawMode`] this tool draws as a shape, or `None` for the
    /// brush / disabled tools (which paint per-pointer, not as a closed shape).
    /// Mirrors silx `MaskToolsWidget._drawingMode` for the rectangle / ellipse /
    /// polygon draw shapes. This is the single source of truth for *which* tools
    /// are shape draws: both the on-plot wiring
    /// ([`MaskToolsWidget::handle_shape_draw`]) and the caller's gate read it,
    /// so a tool becomes a shape draw by adding exactly one arm here.
    pub(crate) fn draw_mode(self) -> Option<DrawMode> {
        match self {
            MaskTool::Rectangle => Some(DrawMode::Rectangle),
            MaskTool::Ellipse => Some(DrawMode::Ellipse),
            MaskTool::Polygon => Some(DrawMode::Polygon),
            // None / Pencil are not shape draws (the brush paints
            // per-pointer; None disables masking).
            MaskTool::None | MaskTool::Pencil => None,
        }
    }
}

/// Number of vertices on the pencil preview, silx `DrawFreeHand._circle`
/// (`numpy.arange(13.0)`, PlotInteraction.py:988).
const PENCIL_PREVIEW_SEGMENTS: usize = 13;

/// The data-space pencil preview polygon, silx `DrawFreeHand.updatePencilShape`
/// (PlotInteraction.py:1002-1017): a circle of `width` image pixels around
/// `center`, scaled per axis by the active image's `scale`, so an ellipse in
/// data space when the two scales differ.
pub(crate) fn pencil_preview_polygon(
    center: (f64, f64),
    width: f64,
    scale: (f64, f64),
) -> Vec<(f64, f64)> {
    let (rx, ry) = (0.5 * width * scale.0.abs(), 0.5 * width * scale.1.abs());
    (0..PENCIL_PREVIEW_SEGMENTS)
        .map(|i| {
            let a = i as f64 * std::f64::consts::TAU / PENCIL_PREVIEW_SEGMENTS as f64;
            (center.0 + rx * a.cos(), center.1 + ry * a.sin())
        })
        .collect()
}

/// Paint the pencil preview of `width` image pixels at the pointer on the
/// foreground layer `layer`, clipped to the data area, unfilled in `color`
/// (silx `setSelectionArea(polygon, fill="none")`); shown while hovering and
/// while painting (silx `Idle.onMove` and `Select.onMove`). `image_scale` is
/// the plot's active image scale, `(1, 1)` without one. The one renderer of
/// the image and scatter mask pencil previews.
pub(crate) fn paint_pencil_preview(
    ui: &egui::Ui,
    pr: &PlotResponse,
    stroke_active: bool,
    width: f64,
    image_scale: (f64, f64),
    color: Color32,
    layer: &'static str,
) {
    let area = pr.transform.area;
    // The latest pointer position: egui keeps reporting it while a stroke
    // holds the button, even outside the plot.
    let response = &pr.response;
    let pointer = response.hover_pos().or_else(|| {
        stroke_active
            .then(|| response.ctx.input(|i| i.pointer.latest_pos()))
            .flatten()
    });
    let Some(cursor) = pencil_preview_cursor(pointer, area, stroke_active) else {
        return;
    };
    let center = pr.transform.pixel_to_data(cursor);
    let mut outline: Vec<egui::Pos2> = pencil_preview_polygon(center, width, image_scale)
        .iter()
        .map(|&(x, y)| pr.transform.data_to_pixel(x, y))
        .collect();
    if let Some(&first) = outline.first() {
        outline.push(first); // close the ring (silx polygon, fill="none")
    }
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique(layer),
        ))
        .with_clip_rect(area);
    let dpi = crate::core::items::dots_per_inch(ui.ctx());
    for shape in preview_outline_shapes(&outline, color, dpi) {
        painter.add(shape);
    }
}

/// Threshold masking mode, mirroring the silx threshold action group
/// (`belowThresholdAction` / `betweenThresholdAction` / `aboveThresholdAction`
/// in `_BaseMaskToolsWidget._initThresholdGroupBox`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThresholdMode {
    /// Mask where `data < min`.
    Below,
    /// Mask where `min <= data <= max`.
    Between,
    /// Mask where `data > max`.
    Above,
}

impl ThresholdMode {
    /// The modes in silx's button order.
    pub const ALL: [ThresholdMode; 3] = [
        ThresholdMode::Below,
        ThresholdMode::Between,
        ThresholdMode::Above,
    ];

    /// Icon of the mode's selector button (silx `_initThresholdGroupBox`).
    pub fn icon(self) -> &'static str {
        match self {
            ThresholdMode::Below => "plot-roi-below",
            ThresholdMode::Between => "plot-roi-between",
            ThresholdMode::Above => "plot-roi-above",
        }
    }

    /// Text of the apply button (silx `applyMaskBtn.setText` in
    /// `_thresholdActionGroupTriggered`).
    pub fn apply_label(self) -> &'static str {
        match self {
            ThresholdMode::Below => "Mask below",
            ThresholdMode::Between => "Mask between",
            ThresholdMode::Above => "Mask above",
        }
    }

    /// Tooltip of the mode's action, also the apply button's tooltip (silx
    /// `_initThresholdGroupBox`).
    pub fn tooltip(self) -> &'static str {
        match self {
            ThresholdMode::Below => "Mask image where values are below given threshold",
            ThresholdMode::Between => "Mask image where values are within given range",
            ThresholdMode::Above => "Mask image where values are above given threshold",
        }
    }

    /// Whether the Min field is shown (`minLineEdit.setVisible`).
    pub fn shows_min(self) -> bool {
        self != ThresholdMode::Above
    }

    /// Whether the Max field is shown (`maxLineEdit.setVisible`).
    pub fn shows_max(self) -> bool {
        self != ThresholdMode::Below
    }
}

/// The active image as the mask panel sees it (silx `__imageUpdated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskImageInfo {
    pub visible: bool,
    pub width: usize,
    pub height: usize,
    /// A 2D scalar image; an RGB(A) image is 3D data.
    pub scalar: bool,
}

/// What the active image lets the mask panel do, as silx
/// `MaskToolsWidget._setMaskedImage` / `__imageUpdated` decide it:
/// `setEnabled(image.isVisible() and data.size != 0)` for the whole panel and
/// `thresholdGroup.setEnabled(data.ndim == 2)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskPanelState {
    /// No active image, or it is hidden or empty.
    Disabled,
    /// Enabled, but the threshold group is not (non-2D data).
    NoThreshold,
    Full,
}

impl MaskPanelState {
    pub fn for_image(image: Option<MaskImageInfo>) -> Self {
        match image {
            Some(i) if i.visible && i.width * i.height != 0 => {
                if i.scalar {
                    MaskPanelState::Full
                } else {
                    MaskPanelState::NoThreshold
                }
            }
            _ => MaskPanelState::Disabled,
        }
    }

    pub fn panel_enabled(self) -> bool {
        self != MaskPanelState::Disabled
    }

    pub fn threshold_enabled(self) -> bool {
        self == MaskPanelState::Full
    }
}

/// Default maximum number of mask snapshots kept for undo, matching silx
/// `BaseMask.historyDepth`.
const DEFAULT_HISTORY_DEPTH: usize = 10;

/// Bounded undo/redo history of mask snapshots, mirroring the silx
/// `BaseMask` history machinery (`_history` / `_redo` lists, `historyDepth`,
/// `commit` / `undo` / `redo`).
///
/// The `history` stack always holds at least one baseline snapshot once
/// [`reset`](Self::reset) has run; `undo` is possible only when more than one
/// snapshot is stored.
///
/// Shared with the scatter mask (1D per-point buffer) via crate visibility;
/// the snapshot type is an opaque `Vec<u8>` so the same machinery serves both
/// the 2D image mask and the 1D scatter mask.
pub(crate) struct MaskHistory {
    history: Vec<Vec<u8>>,
    redo: Vec<Vec<u8>>,
    depth: usize,
}

impl MaskHistory {
    /// Create a history seeded with `mask` as the single baseline snapshot.
    ///
    /// Mirrors silx `resetHistory` after construction: `_history = [mask]`,
    /// `_redo = []`.
    pub(crate) fn new(mask: &[u8]) -> Self {
        Self {
            history: vec![mask.to_vec()],
            redo: Vec::new(),
            depth: DEFAULT_HISTORY_DEPTH,
        }
    }

    /// Reset the history to a single baseline snapshot of `mask`.
    ///
    /// Mirrors silx `BaseMask.resetHistory`.
    pub(crate) fn reset(&mut self, mask: &[u8]) {
        self.history = vec![mask.to_vec()];
        self.redo.clear();
    }

    /// Append `mask` to the history if it represents a new state.
    ///
    /// Mirrors silx `BaseMask.commit`: commits when the redo stack is
    /// non-empty (a new action invalidates redo) or when `mask` differs from
    /// the last snapshot. The redo stack is cleared on commit, and the
    /// history is trimmed from the front to at most `depth` snapshots.
    pub(crate) fn commit(&mut self, mask: &[u8]) {
        let differs = self.history.last().map(|last| last != mask).unwrap_or(true);
        if self.history.is_empty() || !self.redo.is_empty() || differs {
            self.redo.clear();
            // silx pops from the front while len >= depth, then appends, so
            // the post-append length is at most `depth`.
            while self.history.len() >= self.depth {
                self.history.remove(0);
            }
            self.history.push(mask.to_vec());
        }
    }

    /// Restore the previous snapshot, returning it, if any.
    ///
    /// Mirrors silx `BaseMask.undo`: requires more than one snapshot; the
    /// popped state is pushed onto the redo stack and the new last snapshot
    /// is returned.
    pub(crate) fn undo(&mut self) -> Option<Vec<u8>> {
        if self.history.len() > 1 {
            let popped = self.history.pop().expect("len > 1");
            self.redo.push(popped);
            Some(self.history.last().expect("len >= 1").clone())
        } else {
            None
        }
    }

    /// Restore the most recently undone snapshot, returning it, if any.
    ///
    /// Mirrors silx `BaseMask.redo`: pops the redo stack, pushes it back onto
    /// the history and returns it.
    pub(crate) fn redo(&mut self) -> Option<Vec<u8>> {
        if let Some(snapshot) = self.redo.pop() {
            self.history.push(snapshot.clone());
            Some(snapshot)
        } else {
            None
        }
    }

    /// Whether an undo is currently possible (silx `sigUndoable`).
    pub(crate) fn can_undo(&self) -> bool {
        self.history.len() > 1
    }

    /// Whether a redo is currently possible (silx `sigRedoable`).
    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// A widget for interactively drawing a multi-level mask over a 2D image.
///
/// The mask mirrors silx `ImageMask`: a `uint8` array the same shape as the
/// image, where `0` means unmasked and `1..=255` are the (up to 254)
/// non-overlapping mask levels. Drawing writes the current [`level`].
///
/// [`level`]: Self::level
/// Which silx `DatasetDialog` mode the HDF5 dataset picker is in.
///
/// Mirrors `DatasetDialog.LoadMode`/`SaveMode`: load offers only the existing 2D
/// datasets to read; save lets the user name the dataset to write (a new name or
/// an existing one to overwrite).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum H5PickerMode {
    Load,
    Save,
}

/// Cross-frame state of the HDF5 "Select a 2D dataset" picker (silx
/// `DatasetDialog`).
///
/// The dataset-choice *logic* is a pure, headlessly-tested seam
/// ([`for_load`](Self::for_load)/[`for_save`](Self::for_save)/
/// [`resolved_path`](Self::resolved_path)); only the modal that drives it is an
/// egui UI shim (rendered by [`MaskToolsWidget::show_toolbar`]).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct H5DatasetPicker {
    /// The HDF5 file the dataset choice applies to.
    path: std::path::PathBuf,
    /// The existing 2D datasets in the file (silx tree filtered to datasets).
    /// Load offers these to pick; save shows them as overwrite shortcuts.
    datasets: Vec<String>,
    mode: H5PickerMode,
    /// The chosen (load) or typed (save) dataset path. Load seeds it to the
    /// first existing dataset; save seeds it to silx's default `mask`.
    name: String,
    modal: Modal,
}

#[cfg(not(target_arch = "wasm32"))]
impl H5DatasetPicker {
    /// A load picker over the existing 2D datasets, seeded to the first one
    /// (silx `DatasetDialog.LoadMode`).
    fn for_load(path: std::path::PathBuf, datasets: Vec<String>) -> Self {
        let name = datasets.first().cloned().unwrap_or_default();
        Self {
            path,
            datasets,
            mode: H5PickerMode::Load,
            name,
            modal: Modal::open(),
        }
    }

    /// A save picker seeded to silx's default `mask` dataset name, showing the
    /// existing datasets as overwrite shortcuts (silx `DatasetDialog.SaveMode`).
    fn for_save(path: std::path::PathBuf, datasets: Vec<String>) -> Self {
        Self {
            path,
            datasets,
            mode: H5PickerMode::Save,
            name: "mask".to_string(),
            modal: Modal::open(),
        }
    }

    /// The resolved dataset path, or `None` when nothing is selectable (silx
    /// leaves OK disabled then).
    ///
    /// Mirrors silx `DatasetDialog._updateUrl`'s new-name rule
    /// (`newDatasetName.lstrip("/")`): strip leading `/`, and treat an empty
    /// result as no selection.
    fn resolved_path(&self) -> Option<String> {
        let p = self.name.trim_start_matches('/');
        if p.is_empty() {
            None
        } else {
            Some(p.to_string())
        }
    }
}

/// The HDF5 step of a load or save that waits on the user across frames.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) enum H5Pending {
    /// silx `_selectDataset`'s "Select a 2D dataset" dialog.
    Pick(H5DatasetPicker),
    /// silx `_saveToHdf5`'s "Confirm overwrite" question for the dataset
    /// `data_path` that already exists in `path` (MaskToolsWidget.py:158-168).
    ConfirmOverwrite {
        path: std::path::PathBuf,
        data_path: String,
        modal: Modal,
    },
}

/// Whether the HDF5 file at `path` holds a dataset at `data_path`, the one
/// [`write_mask_hdf5`](crate::render::save::write_mask_hdf5) replaces.
#[cfg(not(target_arch = "wasm32"))]
fn h5_dataset_exists(path: &std::path::Path, data_path: &str) -> io::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let file = rust_hdf5::H5File::open(path).map_err(|e| io::Error::other(e.to_string()))?;
    let names = file
        .dataset_names()
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(names.iter().any(|name| name == data_path))
}

/// Multiple-mask mode (silx `setMultipleMasks`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MultipleMasks {
    /// Up to 255 non-overlapping levels (silx `'exclusive'`, the default).
    #[default]
    Exclusive,
    /// One binary level; the level slider and Clear all are hidden (`'single'`).
    Single,
}

/// What `sigMaskChanged` / `sigMaskSaved` / `sigMaskLoaded` carry (silx
/// `_BaseMaskToolsWidget.py:381-384`); read them with
/// [`MaskToolsWidget::drain_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaskEvent {
    Changed,
    Saved(std::path::PathBuf),
    Loaded(std::path::PathBuf),
}

pub struct MaskToolsWidget {
    /// Whether the plot is in pan mode, which is what checks silx's `browseAction`
    /// button; the owning plot sets it each frame. A widget without a plot
    /// treats "no draw tool" as pan.
    pub(crate) pan_checked: bool,
    /// The pan button was clicked; the owning plot takes it and switches mode.
    pub(crate) pan_requested: bool,
    /// Per-pixel mask level in image (row, col) order: `0` is unmasked,
    /// `1..=255` is a mask level.
    pub mask: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Base overlay RGB applied to every mask level without a per-level
    /// override (silx `_defaultOverlayColor`, default `rgba("gray")`). Only the
    /// RGB channels drive the overlay color; the per-level alpha is computed by
    /// the LUT rule ([`alpha`](Self::alpha) / the selected-level highlight), so
    /// the alpha byte of this color is ignored.
    pub color: Color32,

    /// Current mask level edited by the drawing tools (silx `levelSpinBox`,
    /// range 1..=255). Also the highlighted level: it gets full
    /// [`alpha`](Self::alpha) in the overlay, every other masked level gets
    /// `alpha / 2` (silx `_setMaskColors`).
    pub level: u8,

    /// Overlay transparency in `[0, 1]` (silx `transparencySlider.value() /
    /// maximum()`, default `0.8` = the silx slider's default `8/10`). The
    /// selected level renders at this alpha; other masked levels at half.
    pub alpha: f32,

    colors: MaskColors,

    pub active_tool: MaskTool,
    pub brush_size: u32,
    /// Data-space position of cell `(0, 0)` (silx `_origin`, the active image's origin).
    origin: (f64, f64),
    /// Data-space size of one cell (silx `_scale`, the active image's scale).
    scale: (f64, f64),

    /// Mask vs. unmask direction for the shape draws (rectangle / ellipse /
    /// polygon), mirroring silx `maskStateGroup` (`_BaseMaskToolsWidget.py:802`):
    /// `true` masks the current level, `false` unmasks it. Holding **Ctrl**
    /// during a draw inverts it, matching silx `_isMasking()`
    /// (`_BaseMaskToolsWidget.py:1175-1177`). The pencil follows it too; Ctrl inverts it.
    pub mask_state: bool,

    /// The threshold group box's mode and Min / Max texts.
    pub threshold: ThresholdState,

    history: MaskHistory,
    mask_handle: Option<ItemHandle>,
    is_dirty: bool,
    /// Mask level the uploaded overlay was built for; the LUT highlights it
    /// (silx `_setMaskColors(level, alpha)`), so a different `level` makes the
    /// overlay stale even though `level` is a public field.
    uploaded_level: Option<u8>,
    /// Last array cell `(row, col)` painted in the current pencil
    /// stroke, or `None` between strokes. Mirrors silx `_lastPencilPos`: it
    /// anchors the interpolating line so a fast drag leaves no gap, and is
    /// cleared when the stroke finishes or the image geometry changes.
    last_pencil_pos: Option<(i64, i64)>,

    /// Whether a pencil stroke is running (button pressed on the plot,
    /// not yet released). The direction is not stored: silx re-reads
    /// `_isMasking()` on every pencil event (`MaskToolsWidget.py:855`), so
    /// Ctrl pressed mid-stroke takes effect at once.
    stroke_active: bool,

    /// In-progress on-plot shape draw (rectangle / ellipse / polygon), or `None`
    /// when no shape tool is mid-draw. Mirrors the draw state silx keeps while a
    /// `MaskToolsWidget` draw mode is active; the finished shape masks the
    /// current level via [`Self::fill_from_draw`]. Cleared on a geometry change
    /// (the old draw refers to stale coordinates) and when leaving a shape tool.
    shape_draw: Option<ShapeDraw>,

    /// Cross-frame state for the HDF5 "Select a 2D dataset" picker (silx
    /// `DatasetDialog`, opened by `_selectDataset`). The rfd file dialog resolves
    /// first (blocking, native); the dataset choice is then made in the egui
    /// modal rendered by [`show_toolbar`](Self::show_toolbar) across frames, so
    /// the request is parked here meanwhile, then the overwrite question.
    /// `None` when no HDF5 step is pending.
    #[cfg(not(target_arch = "wasm32"))]
    pending_h5: Option<H5Pending>,
    /// The box Load or Save raised, shown until dismissed.
    message: Option<MaskMessage>,

    multiple_masks: MultipleMasks,
    /// False while the active image is missing or hidden (silx `setEnabled`,
    /// MaskToolsWidget.py:511,586); the toolbar greys out and draws are ignored.
    enabled: bool,
    /// Directory the load/save dialogs open in (silx `setMaskFileDirectory`).
    mask_file_dir: Option<std::path::PathBuf>,
    /// Pending signals; behind a lock because the `save_*` methods take `&self`.
    events: std::sync::Mutex<Vec<MaskEvent>>,
}

/// silx `FloatEdit`: a right-aligned line edit spanning the rest of the row,
/// printing the value as `%g`. Text is parsed as it is typed; unparsable text
/// leaves the value alone and is replaced by the value once focus is lost.
/// Gap between neighbouring framed tool buttons: Fusion's 25 px pitch over
/// 24 px buttons.
const FRAMED_BUTTON_GAP: f32 = 1.0;

/// Extra gap silx's action layout leaves between button groups (measured 32 px
/// pitch where neighbours sit 25 px apart).
const FRAMED_GROUP_GAP: f32 = 7.0;

/// Layout margins of the mask panel (`QVBoxLayout` m=9), all round.
const PANEL_MARGIN: f32 = 9.0;

/// Qt's margin, all round, on a child widget's layout that silx leaves unset
/// (qtgeom: `ColormapPercentilesWidget`'s plain `QHBoxLayout` is m=9).
const QT_CHILD_MARGIN: f32 = 9.0;

/// Row heights Qt gives the widgets in silx's group boxes (qtgeom hints):
/// tool-button rows, push buttons and line edits, spin boxes, and the
/// Display slider with its two caption lines.
const TOOL_ROW: f32 = 23.0;
const PUSH_ROW: f32 = 25.0;
const DISPLAY_SLIDER_ROW: f32 = 17.0;
const DISPLAY_CAPTION_ROW: f32 = 14.0;
const DISPLAY_ROWS: f32 = DISPLAY_SLIDER_ROW + QT_LAYOUT_SPACING + DISPLAY_CAPTION_ROW;

/// The mask panel's `sizeHint` width: its widest row, the seven action buttons
/// (24 px each, [`FRAMED_BUTTON_GAP`] apart and a further [`FRAMED_GROUP_GAP`]
/// between the Load/Save, Undo/Redo and Invert/Clear groups), plus the group
/// box's 24 px of margin and frame and the panel's own layout margins.
fn panel_width() -> f32 {
    7.0 * 24.0
        + 4.0 * FRAMED_BUTTON_GAP
        + 2.0 * (FRAMED_BUTTON_GAP + FRAMED_GROUP_GAP)
        + 24.0
        + 2.0 * PANEL_MARGIN
}

/// The mask panel's `sizeHint` height: the Mask, Draw tools, Threshold and
/// Other tools group boxes' hints, the layout's 6 px between them, and the
/// panel's margins, with the Mask box's spin box row `spin_box` px high.
fn panel_height(frame_top: f32, spin_box: f32) -> f32 {
    let groups = [
        group_box_hint_height(frame_top, &[TOOL_ROW, spin_box, DISPLAY_ROWS]),
        group_box_hint_height(frame_top, &[TOOL_ROW]),
        group_box_hint_height(frame_top, &[TOOL_ROW, PUSH_ROW, PUSH_ROW]),
        group_box_hint_height(frame_top, &[PUSH_ROW]),
    ];
    groups.iter().sum::<f32>() + (groups.len() - 1) as f32 * QT_LAYOUT_SPACING + 2.0 * PANEL_MARGIN
}

/// The mask panel's `sizeHint` in `ui`'s font, which sizes its dock.
pub(crate) fn panel_hint(ui: &egui::Ui) -> egui::Vec2 {
    let spin_box = crate::widget::form::body_spin_box_height(ui);
    egui::vec2(
        panel_width(),
        panel_height(group_box_frame_top(ui, false), spin_box),
    )
}

/// The mask panel's own `QVBoxLayout` (silx `_BaseMaskToolsWidget`; the dock
/// adds none): 9 px margins all round and 6 px between its items. Group boxes
/// are laid out only in it, so the gap between them is the layout's whatever
/// the host's item spacing.
pub(crate) struct MaskPanel<'u>(&'u mut egui::Ui);

impl MaskPanel<'_> {
    /// A new panel in `ui` holding the items `add` lays out, its text at the
    /// whole ppem.
    pub(crate) fn show<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut MaskPanel<'_>) -> R) -> R {
        crate::widget::qt_font_metrics::whole_ppem(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(PANEL_MARGIN)
                .show(ui, |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    ui.spacing_mut().item_spacing.y = QT_LAYOUT_SPACING;
                    add(&mut MaskPanel(ui))
                })
                .inner
        })
    }

    /// The items `add` lays out, in Fusion's disabled palette unless `enabled`.
    pub(crate) fn enabled<R>(
        &mut self,
        enabled: bool,
        add: impl FnOnce(&mut MaskPanel<'_>) -> R,
    ) -> R {
        self.0
            .fusion_enabled_ui(enabled, |ui| add(&mut MaskPanel(ui)))
            .inner
    }

    pub(crate) fn ctx(&self) -> &egui::Context {
        self.0.ctx()
    }

    /// A titled group box: [`group_box`].
    pub(crate) fn group_box<R>(&mut self, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        group_box(self.0, title, add)
    }
}

/// A form row of exactly `height` px (silx's field height) with its widgets
/// centred in it, so a caption sits on the middle of the field in any layout.
pub(crate) fn form_row<R>(
    ui: &mut egui::Ui,
    height: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    // The row takes exactly its Qt height, whatever its widgets measure, and
    // its cells sit the layout's 6 px apart.
    let (_, slot) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(slot)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = QT_LAYOUT_SPACING;
    add(&mut row)
}

/// Qt's rich-text `<small>`: the base font's point size scaled by 0.8 and
/// rounded to a whole point (9 pt, 12 px -> 7 pt, 9.33 px), returned in px.
fn qt_small_px(body_px: f32) -> f32 {
    const PX_PER_PT: f32 = 4.0 / 3.0;
    (body_px / PX_PER_PT * 0.8).round().max(1.0) * PX_PER_PT
}

/// A form row's caption in its `QLabel::sizeHint` box, the text's bounding
/// width rounded up ([`crate::widget::qt_font_metrics::text_width`]), so the
/// field after it starts where Qt's does; the response's rect is that box.
pub(crate) fn form_caption(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
    let mut response = ui.label(text);
    ui.add_space(width - response.rect.width());
    response.rect.set_width(width);
    response
}

/// silx `levelSpinBox` row (`_BaseMaskToolsWidget.py:588`): returns whether
/// `level` changed.
pub(crate) fn level_row(ui: &mut egui::Ui, level: &mut u8) -> bool {
    let height = crate::widget::form::body_spin_box_height(ui);
    form_row(ui, height, |ui| {
        let caption = form_caption(ui, "Mask level:");
        spin_box(
            ui,
            level,
            1..=255,
            caption.id,
            "Choose which mask level is edited.\n\
             A mask can have up to 255 non-overlapping levels.",
            "Increase mask level",
            "Decrease mask level",
        )
        .changed()
    })
}

/// silx `_createPencilSettings` (`_BaseMaskToolsWidget.py:827-846`): a
/// `QGridLayout` silx leaves at Qt's [`QT_CHILD_MARGIN`] and 6 px spacing, with
/// "Pencil size:" in column 0 and, in column 1, the spin box (1-1024) over a
/// 1-50 slider, both stretched to the grid's right edge and editing `size`.
pub(crate) fn pencil_rows(ui: &mut egui::Ui, size: &mut u32) {
    const TIP: &str =
        "Set pencil drawing tool size in pixels of the image on which to make the mask.";
    egui::Frame::NONE
        .inner_margin(QT_CHILD_MARGIN)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = QT_LAYOUT_SPACING;
            let height = crate::widget::form::body_spin_box_height(ui);
            let column = form_row(ui, height, |ui| {
                let caption = form_caption(ui, "Pencil size:");
                let spec = SpinSpec {
                    range: 1..=1024u32,
                    decimals: None,
                    step: |v, up| {
                        if up {
                            v.saturating_add(1)
                        } else {
                            v.saturating_sub(1)
                        }
                    },
                    caption: caption.id,
                    tooltip: TIP,
                    up_label: "Increase pencil size",
                    down_label: "Decrease pencil size",
                };
                let width = ui.available_width();
                spin_box_by_width(ui, size, &spec, width);
                caption.rect.width() + ui.spacing().item_spacing.x
            });
            let thickness = crate::widget::fusion_slider::cross(false).thickness;
            form_row(ui, thickness, |ui| {
                ui.add_space(column);
                let length = ui.available_width();
                ui.add(FusionSlider::new(size, 1..=50).length(length))
                    .on_hover_text(TIP);
            });
        });
}

/// silx `_initTransparencyWidget` (`_BaseMaskToolsWidget.py:554-579`): the
/// "Display:" slider over the group's width with `<small><b>` "Transparent" /
/// "Opaque" captions under its ends. Returns whether `alpha` changed.
pub(crate) fn display_rows(ui: &mut egui::Ui, alpha: &mut f32) -> bool {
    let mut changed = false;
    let mut label_width = 0.0;
    form_row(ui, DISPLAY_SLIDER_ROW, |ui| {
        label_width = form_caption(ui, "Display:").rect.width() + ui.spacing().item_spacing.x;
        let length = ui.available_width();
        changed = ui
            .add(FusionSlider::new(alpha, 0.3..=1.0).step(0.1).length(length))
            .on_hover_text("Set the transparency of the mask display")
            .changed();
    });
    // The labels sit under the slider's two ends (grid columns 1 and 3), in
    // their own 14 px grid row.
    ui.add_space(QT_LAYOUT_SPACING - ui.spacing().item_spacing.y);
    form_row(ui, DISPLAY_CAPTION_ROW, |ui| {
        ui.add_space(label_width);
        let body = crate::widget::qt_font_metrics::point_size_body(ui.style()).size;
        let font = crate::widget::plot_font::bold_font_id(ui.ctx(), qt_small_px(body));
        let caption = |t| egui::RichText::new(t).font(font.clone());
        ui.label(caption("Transparent"));
        let opaque = ui
            .painter()
            .layout_no_wrap("Opaque".into(), font.clone(), egui::Color32::WHITE)
            .size()
            .x;
        ui.add_space((ui.available_width() - opaque).max(0.0));
        ui.label(caption("Opaque"));
    });
    changed
}

/// silx `drawActionGroup` and `maskStateGroup` (`_BaseMaskToolsWidget.py:
/// 760-815`): the tool buttons, then the Mask / Unmask radios once a tool is
/// active. Ctrl inverts the direction during a draw (silx `_isMasking()`).
pub(crate) fn draw_tool_rows(
    ui: &mut egui::Ui,
    tool: &mut MaskTool,
    mask_state: &mut bool,
    pan_checked: bool,
) -> bool {
    let mut pan_clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = QT_LAYOUT_SPACING;
        for (t, icon, tip) in [
            (MaskTool::None, "pan", "Disable masking"),
            (
                MaskTool::Rectangle,
                "shape-rectangle",
                "Rectangle selection tool: (Un)Mask a rectangular region R",
            ),
            (
                MaskTool::Ellipse,
                "shape-ellipse",
                "Elipse selection tool: (Un)Mask a elipse region R",
            ),
            (
                MaskTool::Polygon,
                "shape-polygon",
                "Polygon selection tool: (Un)Mask a polygonal region S\n\
                 Left-click to place new polygon corners\n\
                 Left-click on first corner to close the polygon",
            ),
            (
                MaskTool::Pencil,
                "draw-pencil",
                "Pencil tool: (Un)Mask using a pencil P",
            ),
        ] {
            let checked = if t == MaskTool::None {
                *tool == t && pan_checked
            } else {
                *tool == t
            };
            if icons::framed_icon_button(ui, icon, checked, true, tip).clicked() {
                *tool = t;
                pan_clicked |= t == MaskTool::None;
            }
        }
    });
    if *tool != MaskTool::None {
        ui.horizontal(|ui| {
            ui.selectable_value(mask_state, true, "Mask")
                .on_hover_text("Drawing masks with current level. Press Ctrl to unmask");
            ui.selectable_value(mask_state, false, "Unmask")
                .on_hover_text("Drawing unmasks with current level. Press Ctrl to mask");
        });
    }
    pan_clicked
}

/// A `QPushButton` stretched over the group column (silx `applyMaskBtn`,
/// `maskNanBtn`), with its tooltip; returns whether it was clicked.
pub(crate) fn column_push_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    tooltip: &str,
) -> bool {
    let width = ui.available_width();
    ui.fusion_enabled_ui(enabled, |ui| {
        icons::push_button_sized(ui, text, None, false, false, width)
    })
    .inner
    .on_hover_text(tooltip)
    .clicked()
}

/// silx's threshold mode buttons and `loadColormapRangeBtn`
/// (`_BaseMaskToolsWidget.py:888-910`): selects `mode`, returns whether the
/// colormap-range button was clicked.
pub(crate) fn threshold_mode_row(ui: &mut egui::Ui, mode: &mut ThresholdMode) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = QT_LAYOUT_SPACING;
        for m in ThresholdMode::ALL {
            if icons::framed_icon_button(ui, m.icon(), *mode == m, true, m.tooltip()).clicked() {
                *mode = m;
            }
        }
        // `loadColormapRangeBtn`, after an expanding spacer.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icons::framed_icon_button(
                ui,
                "view-refresh",
                false,
                true,
                "Set min and max values from current colormap range",
            )
            .clicked()
        })
        .inner
    })
    .inner
}

/// silx's threshold group (`_initThresholdGroupBox`): the checked mode and
/// the texts of the Min and Max `FloatEdit`s, which open on
/// `FloatEdit(value=0)`'s "0" (_BaseMaskToolsWidget.py:917-926).
#[derive(Clone, Debug, PartialEq)]
pub struct ThresholdState {
    pub mode: ThresholdMode,
    pub min: String,
    pub max: String,
}

impl Default for ThresholdState {
    fn default() -> Self {
        Self {
            mode: ThresholdMode::Below,
            min: "0".into(),
            max: "0".into(),
        }
    }
}

/// The threshold silx's apply button masks with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Threshold {
    /// Mask where `data < min`.
    Below(f64),
    /// Mask where `min <= data <= max`.
    Between(f64, f64),
    /// Mask where `data > max`.
    Above(f64),
}

/// The bounds silx `_loadRangeFromColormapTriggered` loads from an item's
/// `colormap` over its `data` (MaskToolsWidget.py:885-900,
/// ScatterMaskToolsWidget.py:617-629): `numpy.nanmin`/`nanmax` of the data
/// when `colormap["autoscale"]` (both bounds None, colors.py:598-600), none
/// for empty data, where `nanmin` raises; else `vmin` and `vmax`, None for an
/// autoscaled bound.
fn colormap_threshold_range(
    colormap: &Colormap,
    data: &[f64],
) -> Option<(Option<f64>, Option<f64>)> {
    match colormap.vrange() {
        (None, None) => {
            let (min, max) = min_max_with_inf(data);
            (!data.is_empty()).then_some((Some(min), Some(max)))
        }
        bounds => Some(bounds),
    }
}

impl ThresholdState {
    /// silx `_loadRangeFromColormapTriggered`'s `setText(str(bound))` on
    /// both fields.
    fn load_range(&mut self, (min, max): (Option<f64>, Option<f64>)) {
        let text = |bound: Option<f64>| bound.map_or_else(|| "None".into(), python_repr_float);
        self.min = text(min);
        self.max = text(max);
    }

    /// silx `_maskBtnClicked` (_BaseMaskToolsWidget.py:1210-1231): nothing
    /// while a field the mode uses is empty, else the `FloatEdit.value()` of
    /// each, which rewrites a text it cannot read.
    pub(crate) fn threshold(&mut self) -> Option<Threshold> {
        match self.mode {
            ThresholdMode::Below if !self.min.is_empty() => {
                Some(Threshold::Below(float_edit_value(&mut self.min)))
            }
            ThresholdMode::Between if !self.min.is_empty() && !self.max.is_empty() => {
                let min = float_edit_value(&mut self.min);
                Some(Threshold::Between(min, float_edit_value(&mut self.max)))
            }
            ThresholdMode::Above if !self.max.is_empty() => {
                Some(Threshold::Above(float_edit_value(&mut self.max)))
            }
            _ => None,
        }
    }
}

/// silx's threshold group box (`_initThresholdGroupBox`): the mode buttons,
/// `loadColormapRangeBtn`, which loads the range of the data item's
/// `(colormap, data)` and does nothing without one, the Min and Max fields
/// the mode shows, and the apply button, enabled when `applicable`. Returns
/// the threshold its click masks with.
pub(crate) fn threshold_group(
    panel: &mut MaskPanel<'_>,
    state: &mut ThresholdState,
    applicable: bool,
    item: Option<(&Colormap, &[f64])>,
) -> Option<Threshold> {
    panel.group_box("Threshold", |ui| {
        if threshold_mode_row(ui, &mut state.mode)
            && let Some(range) = item.and_then(|(c, data)| colormap_threshold_range(c, data))
        {
            state.load_range(range);
        }
        let mode = state.mode;
        if mode.shows_min() {
            threshold_field(ui, "Min:", "threshold_min", &mut state.min);
        }
        if mode.shows_max() {
            threshold_field(ui, "Max:", "threshold_max", &mut state.max);
        }
        let clicked = column_push_button(ui, mode.apply_label(), applicable, mode.tooltip());
        clicked.then(|| state.threshold()).flatten()
    })
}

/// A threshold `FloatEdit` row: its text takes every edit's end, so it holds
/// what the field holds once the field loses focus.
fn threshold_field(ui: &mut egui::Ui, caption: &str, id_salt: &str, text: &mut String) {
    let line_edit_height = crate::widget::form::body_line_edit_height(ui);
    let id = ui.make_persistent_id(id_salt);
    form_row(ui, line_edit_height, |ui| {
        form_caption(ui, caption);
        let validator = DoubleValidator::UNBOUNDED;
        let spec = LineEditSpec::FLOAT_EDIT;
        if let Some((end, _)) = committed_line_edit(ui, id, text, &validator, spec).1 {
            *text = end;
        }
    });
}

/// silx's per-level overlay colors (_BaseMaskToolsWidget.py:399-403):
/// `_overlayColors`, the RGB each level was given by `setMaskColors`, and
/// `_defaultColors`, whether the level shows the default overlay color
/// instead. A reset sets only the flags, so the given colors stay listed.
#[derive(Clone, Debug)]
pub(crate) struct MaskColors {
    rgb: Vec<[u8; 3]>,
    default: Vec<bool>,
}

impl MaskColors {
    pub(crate) fn new() -> Self {
        Self {
            rgb: vec![[0; 3]; 256],
            default: vec![true; 256],
        }
    }

    /// silx `setMaskColors(rgb, level)` (_BaseMaskToolsWidget.py:1032-1048).
    pub(crate) fn set(&mut self, rgb: [u8; 3], level: Option<u8>) {
        for l in level.map_or(0..=255, |l| l..=l) {
            self.rgb[l as usize] = rgb;
            self.default[l as usize] = false;
        }
    }

    /// silx `resetMaskColors` (_BaseMaskToolsWidget.py:1018-1030): both of
    /// its branches set every flag (`_defaultColors[None]` broadcasts), so
    /// every level goes back to the default color whatever level is given.
    pub(crate) fn reset(&mut self) {
        self.default.fill(true);
    }

    /// silx `getMaskColors` (_BaseMaskToolsWidget.py:1050-1052).
    pub(crate) fn colors(&self) -> Vec<[f32; 3]> {
        self.rgb
            .iter()
            .map(|c| c.map(|v| f32::from(v) / 255.0))
            .collect()
    }

    /// silx `getCurrentMaskColor` (_BaseMaskToolsWidget.py:979-988).
    pub(crate) fn color(&self, level: u8, base: Color32) -> Color32 {
        let [r, g, b] = self.rgb[level as usize];
        if self.default[level as usize] {
            base
        } else {
            Color32::from_rgb(r, g, b)
        }
    }

    /// The mask colormap of silx `_setMaskColors`
    /// (_BaseMaskToolsWidget.py:990-1016) over the default color `base`.
    pub(crate) fn lut(&self, base: Color32, level: u8, alpha: f32) -> [[u8; 4]; 256] {
        let f = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        let given: Vec<Option<[f32; 3]>> = (self.rgb.iter().zip(&self.default))
            .map(|(&c, &default)| (!default).then(|| f(c)))
            .collect();
        crate::core::colormap::mask_overlay_lut(
            f([base.r(), base.g(), base.b()]),
            &given,
            level,
            alpha,
        )
    }
}

/// The draw a mask widget's shape tool runs, with what it was armed with.
/// silx re-arms it through `setInteractiveMode` on every `_updateColors`, that
/// is on a level, transparency or colour change
/// (_BaseMaskToolsWidget.py:1054-1088), which cancels a draw in progress
/// (PlotInteraction.py:1863-1866).
pub(crate) struct ShapeDraw {
    /// Shape, level, transparency bits and current mask colour.
    arming: (DrawMode, u8, u32, Color32),
    state: DrawState,
}

impl ShapeDraw {
    /// Feed this frame's pointer to the draw in `slot`, armed afresh when it
    /// was armed with other arguments, and again after each finished shape
    /// (silx draws continuously until the mode is left).
    pub(crate) fn drive(
        slot: &mut Option<ShapeDraw>,
        (mode, level, alpha, color): (DrawMode, u8, f32, Color32),
        plot_response: &PlotResponse,
    ) -> Vec<DrawEvent> {
        let arming = (mode, level, alpha.to_bits(), color);
        let draw = match slot {
            Some(draw) if draw.arming == arming => draw,
            _ => slot.insert(ShapeDraw {
                arming,
                state: DrawState::new(mode),
            }),
        };
        // The menu's "Close the polygon" (silx `ClosePolygonInteractionAction`
        // -> `interaction()._validate()`, actions/control.py:653-680).
        let events: Vec<DrawEvent> = if take_close_polygon(&plot_response.response) {
            draw.state.validate().into_iter().collect()
        } else {
            feed_draw_state(
                &mut draw.state,
                &plot_response.response,
                &plot_response.transform,
            )
        };
        if events
            .iter()
            .any(|event| matches!(event, DrawEvent::Finished { .. }))
        {
            draw.state = DrawState::new(mode);
        }
        events
    }

    pub(crate) fn state(&self) -> &DrawState {
        &self.state
    }
}

/// A loaded mask cropped or padded to the image: silx `load`'s
/// `RuntimeWarning` (MaskToolsWidget.py:626-630). Shapes are `(rows, columns)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskResize {
    pub from: (u32, u32),
    pub to: (u32, u32),
}

impl std::fmt::Display for MaskResize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ((h, w), (to_h, to_w)) = (self.from, self.to);
        write!(f, "Mask was resized from ({h}, {w}) to ({to_h}, {to_w})")
    }
}

/// silx `save`'s error for a failed npy or msk write
/// (MaskToolsWidget.py:122-140, ScatterMaskToolsWidget.py:77-87).
pub(crate) fn unwritable(_: io::Error) -> io::Error {
    io::Error::other("Mask file can't be written")
}

/// Python's `OSError.strerror`, which silx's mask boxes show: the text
/// without Rust's " (os error N)" suffix.
pub(crate) fn strerror(e: &io::Error) -> String {
    let text = e.to_string();
    match e.raw_os_error() {
        Some(code) => text
            .strip_suffix(&format!(" (os error {code})"))
            .map_or_else(|| text.clone(), str::to_owned),
        None => text,
    }
}

/// The `QMessageBox` a silx mask widget raises from Load or Save.
#[derive(Debug)]
pub(crate) struct MaskMessage {
    /// silx sets a window title on the save boxes only.
    pub(crate) title: &'static str,
    pub(crate) text: String,
    /// Raised when built, as silx execs the box where it builds it.
    modal: Modal,
}

impl MaskMessage {
    /// `_loadMask`'s Critical box (MaskToolsWidget.py:675-680,
    /// ScatterMaskToolsWidget.py:462-467).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn load_failed(reason: &str) -> Self {
        Self {
            title: "",
            text: format!("Cannot load mask from file. {reason}"),
            modal: Modal::open(),
        }
    }

    /// `_loadMask`'s Warning box (MaskToolsWidget.py:669-674).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn resized(resize: MaskResize) -> Self {
        Self {
            title: "",
            text: format!("Mask loaded but an operation was applied.\n{resize}"),
            modal: Modal::open(),
        }
    }

    /// `_saveMask`'s Critical box (MaskToolsWidget.py:778-790,
    /// ScatterMaskToolsWidget.py:506-518).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn save_failed(path: &std::path::Path, e: &io::Error) -> Self {
        Self {
            title: "Saving mask file",
            text: format!("Cannot save file {}\n{}", path.display(), strerror(e)),
            modal: Modal::open(),
        }
    }
}

/// silx `_saveMask`'s removal of an existing file before a save, and the
/// Critical box it raises instead of saving when the removal fails
/// (MaskToolsWidget.py:759-773, ScatterMaskToolsWidget.py:494-508).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remove_existing(path: &std::path::Path) -> Result<(), MaskMessage> {
    if !path.exists() {
        return Ok(());
    }
    std::fs::remove_file(path).map_err(|e| MaskMessage {
        title: "Removing existing file",
        text: format!("Cannot save.\nInput Output Error: {}", strerror(&e)),
        modal: Modal::open(),
    })
}

/// Draw `message` as the modal `QMessageBox`; OK, Escape or the close button
/// dismisses it.
pub(crate) fn show_mask_message(ctx: &egui::Context, message: &mut Option<MaskMessage>) {
    let Some(shown) = message.as_ref() else {
        return;
    };
    let mut open = true;
    let mut ok = false;
    let window = egui::Window::new(shown.title)
        .id(egui::Id::unique("mask_message_box"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            crate::widget::palette::qwidget_defaults(ui);
            // With one button, Escape presses it.
            ok = crate::widget::print_dialog::escape_rejects(ui);
            ui.label(&shown.text);
            ok |= ui.button("OK").clicked();
        });
    if let Some(window) = window {
        exec_message_box(ctx, shown.modal.id(), &window.response);
    }
    if ok || !open {
        *message = None;
    }
}

/// One of the `_BaseMaskToolsWidget` "Mask" group's actions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MaskAction {
    #[cfg(not(target_arch = "wasm32"))]
    Load,
    #[cfg(not(target_arch = "wasm32"))]
    Save,
    Undo,
    Redo,
    Invert,
    Clear,
    ClearAll,
}

/// The "Mask" group's action row (silx `_initMaskGroupBox`): load, save, undo,
/// redo, invert, clear and (with several levels) clear all, as Fusion tool
/// buttons. Returns the action triggered by a click or by a shortcut.
pub(crate) fn mask_action_row(
    ui: &mut egui::Ui,
    can_undo: bool,
    can_redo: bool,
    clear_all: bool,
) -> Option<MaskAction> {
    let out = std::cell::Cell::new(history_shortcut(ui, can_undo, can_redo));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = FRAMED_BUTTON_GAP;
        let button = |ui: &mut egui::Ui, icon, enabled, tip, action| {
            if icons::framed_icon_button(ui, icon, false, enabled, tip).clicked() {
                out.set(Some(action));
            }
        };
        // The file dialogs behind Load and Save do not exist on wasm32.
        #[cfg(not(target_arch = "wasm32"))]
        {
            button(
                ui,
                "document-open",
                true,
                "Load mask from file",
                MaskAction::Load,
            );
            button(
                ui,
                "document-save",
                true,
                "Save mask to file",
                MaskAction::Save,
            );
        }
        ui.add_space(FRAMED_GROUP_GAP);
        // silx `undoAction` / `redoAction`: the SP_ArrowBack / SP_ArrowForward
        // standard icons, enabled by `sigUndoable` / `sigRedoable`.
        button(
            ui,
            "mask-undo",
            can_undo,
            "Undo last mask change Ctrl+Z",
            MaskAction::Undo,
        );
        button(
            ui,
            "mask-redo",
            can_redo,
            "Redo last undone mask change Ctrl+Y",
            MaskAction::Redo,
        );
        ui.add_space(FRAMED_GROUP_GAP);
        // `invertAction` Ctrl+I (`_BaseMaskToolsWidget.py:649`); `COMMAND` is
        // Ctrl on Windows/Linux and Cmd on macOS, matching Qt's `Qt.CTRL`.
        let invert_shortcut = !blocked_by_modal(ui)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::I));
        button(
            ui,
            "mask-invert",
            true,
            "Invert current mask (Ctrl+I)",
            MaskAction::Invert,
        );
        if invert_shortcut {
            out.set(Some(MaskAction::Invert));
        }
        button(
            ui,
            "mask-clear",
            true,
            "Clear current mask level (Del)",
            MaskAction::Clear,
        );
        if clear_all {
            button(
                ui,
                "mask-clear-all",
                true,
                "Clear all mask levels",
                MaskAction::ClearAll,
            );
        }
    });
    out.get()
}

/// The action of a `QKeySequence.Undo` or `.Redo` key press (silx
/// `undoAction` / `redoAction`, _BaseMaskToolsWidget.py:613-633), which an
/// action fires only while enabled and a focused text field takes for its own
/// history (`QWidgetLineControl::processKeyEvent`).
fn history_shortcut(ui: &egui::Ui, can_undo: bool, can_redo: bool) -> Option<MaskAction> {
    use egui::{Key, Modifiers};
    if ui.ctx().egui_wants_keyboard_input() || blocked_by_modal(ui) {
        return None;
    }
    // Qt matches whole sequences, so Ctrl+Shift+Z is only ever Redo: test it
    // before Ctrl+Z, which egui also matches on it, and stop at the first hit.
    let (modifiers, key, action) = [
        (
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::Z,
            MaskAction::Redo,
        ),
        (Modifiers::COMMAND, Key::Y, MaskAction::Redo),
        (Modifiers::COMMAND, Key::Z, MaskAction::Undo),
    ]
    .into_iter()
    .find(|&(modifiers, key, _)| {
        ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: k, pressed: true, modifiers: m, .. }
                    if *k == key && m.matches_logically(modifiers))
            })
        })
    })?;
    let enabled = match action {
        MaskAction::Undo => can_undo,
        _ => can_redo,
    };
    (enabled && ui.input_mut(|i| i.consume_key(modifiers, key))).then_some(action)
}

impl MaskToolsWidget {
    /// Create a new MaskToolsWidget for an image of the given dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        let mask = vec![0; (width * height) as usize];
        let history = MaskHistory::new(&mask);
        Self {
            mask,
            width,
            height,
            // silx `_defaultOverlayColor = rgba("gray")`, which silx defines as
            // `#a0a0a4` = (160, 160, 164) (gui/colors.py:71; `#808080` is the
            // commented-out `darkGray`, NOT silx's "gray"). Only the RGB drives
            // the overlay color; the alpha is computed by the LUT rule.
            color: Color32::from_rgb(160, 160, 164),
            level: 1,
            // silx transparencySlider default 8/10 = 0.8.
            alpha: 0.8,
            colors: MaskColors::new(),
            active_tool: MaskTool::None,
            pan_checked: true,
            pan_requested: false,
            brush_size: 1,
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            // silx `maskStateGroup` defaults to the "Mask" radio (checkedId 1).
            mask_state: true,
            threshold: ThresholdState::default(),
            history,
            mask_handle: None,
            is_dirty: true, // Force initial upload
            uploaded_level: None,
            last_pencil_pos: None,
            stroke_active: false,
            shape_draw: None,
            #[cfg(not(target_arch = "wasm32"))]
            pending_h5: None,
            message: None,
            multiple_masks: MultipleMasks::Exclusive,
            enabled: true,
            mask_file_dir: None,
            events: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn push_event(&self, event: MaskEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
    }

    /// Mark the mask content changed: re-upload it and signal
    /// [`MaskEvent::Changed`]. Overlay-only edits (colour, transparency,
    /// placement) set `is_dirty` directly and signal nothing.
    fn mask_changed(&mut self) {
        self.is_dirty = true;
        self.push_event(MaskEvent::Changed);
    }

    /// Signal a completed load. silx `load` raises `RuntimeWarning` for a
    /// resized mask before `sigMaskLoaded.emit`, so a resize signals nothing.
    fn finish_load(&self, path: &std::path::Path, resized: Option<MaskResize>) {
        if resized.is_none() {
            self.push_event(MaskEvent::Loaded(path.to_path_buf()));
        }
    }

    /// Take the pending [`MaskEvent`]s, oldest first.
    pub fn drain_events(&self) -> Vec<MaskEvent> {
        std::mem::take(&mut *self.events.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The current multiple-mask mode.
    pub fn multiple_masks(&self) -> MultipleMasks {
        self.multiple_masks
    }

    /// Set the multiple-mask mode (silx `setMultipleMasks`). The current level
    /// is left as it is.
    pub fn set_multiple_masks(&mut self, mode: MultipleMasks) {
        self.multiple_masks = mode;
    }

    /// The mask, row-major, `height` rows of `width` (silx `getSelectionMask`).
    pub fn selection_mask(&self) -> &[u8] {
        &self.mask
    }

    /// Replace the mask (silx `setSelectionMask`): `None` resets it; a mask of
    /// another size is cropped or padded to the image; `Single` mode keeps
    /// only zero/non-zero. Returns the resulting `(height, width)`, or `None`
    /// when `mask.len() != height * width`.
    pub fn set_selection_mask(
        &mut self,
        mask: Option<&[u8]>,
        height: u32,
        width: u32,
    ) -> Option<(u32, u32)> {
        let Some(mask) = mask else {
            self.clear_all();
            self.commit();
            return Some((self.height, self.width));
        };
        if mask.len() != height as usize * width as usize {
            return None;
        }
        let mut data = mask.to_vec();
        if self.multiple_masks == MultipleMasks::Single {
            for c in &mut data {
                *c = u8::from(*c != 0);
            }
        }
        if data == self.mask && (height, width) == (self.height, self.width) {
            return Some((height, width));
        }
        self.store_selection_mask(height, width, data);
        Some((self.height, self.width))
    }

    /// Whether the tools are usable (an image is present and visible).
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Whether [`Self::handle_draw`] draws a polygon, so the plot's menu offers
    /// "Close the polygon" ([`PlotView::with_polygon_draw`](crate::widget::plot_widget::PlotView::with_polygon_draw)).
    pub fn draws_polygon(&self) -> bool {
        self.enabled && self.active_tool == MaskTool::Polygon
    }

    /// Enable or disable the tools; disabling drops the active tool (silx
    /// `setEnabled` + `_updateInteractiveMode`).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.active_tool = MaskTool::None;
            self.end_pencil_stroke();
            self.cancel_shape_draw();
        }
    }

    /// The directory the load/save dialogs start in (silx `maskFileDir`): the
    /// one set, else the current directory, also when the one set is not a
    /// directory.
    pub fn mask_file_directory(&self) -> std::path::PathBuf {
        match &self.mask_file_dir {
            Some(dir) if dir.is_dir() => dir.clone(),
            _ => std::env::current_dir().unwrap_or_default(),
        }
    }

    /// Set that directory (silx `setMaskFileDirectory`); `None` goes back to
    /// the current directory.
    pub fn set_mask_file_directory(&mut self, dir: Option<std::path::PathBuf>) {
        self.mask_file_dir = dir;
    }

    /// Reset the mask to the given dimensions and clear it.
    ///
    /// Mirrors silx `reset(shape)`: a shape change resets the undo history.
    /// Place the mask in data space (silx `_origin` / `_scale`, taken from the
    /// active image): draws are converted to cells through it and the overlay
    /// is positioned with it. Returns `true` if it changed.
    pub fn set_placement(&mut self, origin: (f64, f64), scale: (f64, f64)) -> bool {
        if (origin, scale) == (self.origin, self.scale) {
            return false;
        }
        self.origin = origin;
        self.scale = scale;
        self.is_dirty = true;
        true
    }

    /// The `(origin, scale)` set by [`set_placement`](Self::set_placement).
    pub fn placement(&self) -> ((f64, f64), (f64, f64)) {
        (self.origin, self.scale)
    }

    /// Data point -> fractional cell coordinates `(x, y)`
    /// (silx `(points - origin) / scale`).
    fn to_cell_space(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x - self.origin.0) / self.scale.0,
            (y - self.origin.1) / self.scale.1,
        )
    }

    pub fn reset_geometry(&mut self, width: u32, height: u32) {
        let shape_changed = (width, height) != (self.width, self.height);
        self.width = width;
        self.height = height;
        self.mask = vec![0; (width * height) as usize];
        if shape_changed {
            self.history.reset(&self.mask);
        }
        self.mask_changed();
        // The previous stroke anchor refers to the old geometry; drop it so the
        // next stroke does not interpolate from a stale cell, and end the stroke.
        self.last_pencil_pos = None;
        self.stroke_active = false;
        // An in-progress shape draw refers to the old geometry too; drop it.
        self.shape_draw = None;
    }

    /// Set all pixels of the current level back to `0`.
    ///
    /// Mirrors silx `BaseMask.clear(level)`.
    pub fn clear(&mut self) {
        let level = self.level;
        for cell in &mut self.mask {
            if *cell == level {
                *cell = 0;
            }
        }
        self.mask_changed();
    }

    /// Clear every mask level (reset the whole mask to `0`).
    ///
    /// Mirrors silx `resetSelectionMask` (`reset()` to zeros).
    pub fn clear_all(&mut self) {
        self.mask.fill(0);
        self.mask_changed();
    }

    /// Invert the current mask level over the image.
    ///
    /// `0` pixels become the current level and current-level pixels become
    /// `0`; pixels at other levels are left untouched. Mirrors silx
    /// `BaseMask.invert(level)`: it captures the `level` pixels first, then
    /// turns unmasked pixels into `level`, then clears the captured ones.
    pub fn invert(&mut self) {
        let level = self.level;
        for cell in &mut self.mask {
            if *cell == 0 {
                *cell = level;
            } else if *cell == level {
                *cell = 0;
            }
        }
        self.mask_changed();
    }

    /// Commit the current mask to the undo history.
    ///
    /// Mirrors silx `BaseMask.commit`: call once per completed mask
    /// operation. A snapshot is stored only if the mask changed (or a redo
    /// was pending), and the history is bounded to the default depth (10).
    pub fn commit(&mut self) {
        self.history.commit(&self.mask);
    }

    /// Restore the previous mask snapshot, if any.
    ///
    /// Mirrors silx `BaseMask.undo`. Returns `true` if an undo was applied.
    pub fn undo(&mut self) -> bool {
        if let Some(snapshot) = self.history.undo() {
            self.mask = snapshot;
            self.mask_changed();
            true
        } else {
            false
        }
    }

    /// Restore the most recently undone mask snapshot, if any.
    ///
    /// Mirrors silx `BaseMask.redo`. Returns `true` if a redo was applied.
    pub fn redo(&mut self) -> bool {
        if let Some(snapshot) = self.history.redo() {
            self.mask = snapshot;
            self.mask_changed();
            true
        } else {
            false
        }
    }

    /// Reset the undo history to the current mask as the only baseline.
    ///
    /// Mirrors silx `BaseMask.resetHistory`.
    pub fn reset_history(&mut self) {
        self.history.reset(&self.mask);
    }

    /// Whether an undo is currently possible (silx `sigUndoable`).
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Whether a redo is currently possible (silx `sigRedoable`).
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Set the overlay transparency (silx `transparencySlider` -> alpha).
    ///
    /// `alpha` snaps to the silx slider's steps, `3/10..=10/10` (`setRange(3,
    /// 10)`). Mirrors silx `_updateColors` passing
    /// `transparencySlider.value() / maximum()` to `_setMaskColors`: the
    /// selected level renders at this alpha, other masked levels at half.
    pub fn set_transparency(&mut self, alpha: f32) {
        self.alpha = (alpha * 10.0).round().clamp(3.0, 10.0) / 10.0;
        self.is_dirty = true;
    }

    /// The current overlay transparency in `[0.3, 1]` (silx
    /// `transparencySlider.value() / maximum()`). Symmetric with
    /// [`set_transparency`](Self::set_transparency); defaults to `0.8`
    /// (silx `transparencySlider` default `8/10`).
    pub fn transparency(&self) -> f32 {
        self.alpha
    }

    /// Adapt the base overlay color to the masked image's colormap — the port
    /// of silx `_setOverlayColorForImage` (MaskToolsWidget.py:449-458):
    /// `_defaultOverlayColor = rgba(cursorColorForColormap(colormap["name"]))`,
    /// so the mask stays visible on top of the LUT (pink on gray, green on
    /// inferno, …; the constructor's `rgba("gray")` is only a pre-first-image
    /// placeholder). Call on every image sync; per-level overrides
    /// ([`set_mask_colors`](Self::set_mask_colors)) are untouched, as in silx.
    /// silx's `rgba("black")` branch for non-colormapped (RGBA) images has no
    /// counterpart here — the mask editor only attaches to colormapped images.
    pub fn set_overlay_color_for_colormap(&mut self, colormap: &crate::core::colormap::Colormap) {
        let [r, g, b, _] = colormap.cursor_color;
        let color = Color32::from_rgb(r, g, b);
        if self.color != color {
            self.color = color;
            self.is_dirty = true;
        }
    }

    /// Set the overlay color of one mask level, or of all levels with `None`
    /// (silx `setMaskColors`, _BaseMaskToolsWidget.py:1032-1048).
    pub fn set_mask_colors(&mut self, rgb: [u8; 3], level: Option<u8>) {
        self.colors.set(rgb, level);
        self.is_dirty = true;
    }

    /// Put every mask level back on the base overlay [`color`](Self::color)
    /// (silx `resetMaskColors`, which resets every level for any `level`
    /// argument, _BaseMaskToolsWidget.py:1018-1030). The colors set before
    /// stay listed by [`mask_colors`](Self::mask_colors).
    pub fn reset_mask_colors(&mut self) {
        self.colors.reset();
        self.is_dirty = true;
    }

    /// The colors given per mask level by
    /// [`set_mask_colors`](Self::set_mask_colors), as `[r, g, b]` in `0..=1`
    /// with `[0, 0, 0]` for a level never given one (silx `getMaskColors`,
    /// the 256 x 3 `_overlayColors` array).
    pub fn mask_colors(&self) -> Vec<[f32; 3]> {
        self.colors.colors()
    }

    /// The overlay color of the current mask [`level`](Self::level): its own
    /// color if one is set, else the base overlay [`color`](Self::color)
    /// (silx `getCurrentMaskColor`, _BaseMaskToolsWidget.py:979-988).
    pub fn current_mask_color(&self) -> Color32 {
        self.colors.color(self.level, self.color)
    }

    /// Apply the mask onto a `Plot2D`.
    ///
    /// This should be called every frame after handling interaction,
    /// so the mask visual overlay stays up-to-date.
    ///
    /// The overlay is rendered as direct per-pixel RGBA: each mask level is
    /// mapped through the silx 256-entry mask LUT
    /// ([`crate::core::colormap::mask_overlay_lut`], faithful to
    /// `_BaseMaskToolsWidget._setMaskColors`) and uploaded via the RGBA image
    /// path. Level 0 is transparent, the selected level gets full alpha, other
    /// masked levels half. The overlay z is set one above the active image
    /// (silx `MaskToolsWidget.py:482`, `z = activeImage.getZValue() + 1`).
    pub fn apply(&mut self, plot: &mut Plot2D) {
        if !self.overlay_stale() {
            return;
        }

        let lut = self.colors.lut(self.color, self.level, self.alpha);
        let rgba = mask_overlay_rgba(&self.mask, &lut);

        if let Some(handle) = self.mask_handle {
            // Update existing mask image
            if !self.update_overlay(plot, handle, &rgba) {
                // If update fails (e.g. size mismatch), clear handle to force recreation
                plot.remove(handle);
                self.mask_handle = None;
            }
        }

        if self.mask_handle.is_none() {
            // New handle: add the resolved per-level RGBA as a Mask-kind item.
            if let Ok(handle) = plot.add_rgba_mask(self.width, self.height, &rgba)
                && self.update_overlay(plot, handle, &rgba)
            {
                self.mask_handle = Some(handle);
            }
        }

        // silx MaskToolsWidget.py:482 `z = activeImage.getZValue() + 1`: draw
        // the overlay one layer above the active image (silx default _z = 1
        // when there is no active image).
        if let Some(handle) = self.mask_handle {
            let z = overlay_z_value(plot.active_image().map(|img| plot.item_z_value(img)));
            plot.set_item_z(handle, z);
        }

        self.mark_uploaded();
    }

    /// Whether the overlay must be rebuilt: the mask, colours, transparency or
    /// placement changed, or the highlighted level moved.
    fn overlay_stale(&self) -> bool {
        self.is_dirty || self.uploaded_level != Some(self.level)
    }

    fn mark_uploaded(&mut self) {
        self.is_dirty = false;
        self.uploaded_level = Some(self.level);
    }

    /// Upload `rgba` to the overlay item at the mask's origin and scale
    /// (silx `maskItem.setOrigin` / `setScale`, `MaskToolsWidget.py:388-389`).
    fn update_overlay(&self, plot: &mut Plot2D, handle: ItemHandle, rgba: &[[u8; 4]]) -> bool {
        let mut spec = ImageSpec::rgba(self.width, self.height, rgba);
        spec.origin = self.origin;
        spec.scale = self.scale;
        plot.update_image_spec(handle, spec)
    }

    /// [`threshold_group`] over the active image's `pixels` and its
    /// `colormap`, if the active item is a colormapped image; `applicable`
    /// whether the pixels match the mask size.
    pub(crate) fn show_threshold_group(
        &mut self,
        panel: &mut MaskPanel<'_>,
        pixels: &[f64],
        applicable: bool,
        colormap: Option<&Colormap>,
    ) {
        let item = colormap.map(|c| (c, pixels));
        if let Some(threshold) = threshold_group(panel, &mut self.threshold, applicable, item) {
            self.update_threshold(pixels, threshold);
            self.commit();
        }
    }

    /// Show the mask panel in its own Qt layout: the Mask and Draw tools group
    /// boxes (silx `MaskToolsWidget`; its Threshold and Other tools groups need
    /// the plot's image, so `Plot2D`'s mask dock adds them).
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) {
        let background = crate::widget::palette::theme_background(ui.visuals());
        crate::widget::palette::with_plot_palette(ui, background, |ui| {
            MaskPanel::show(ui, |panel| self.show_tool_groups(panel));
        })
    }

    /// The Mask and Draw tools group boxes, the top of the mask panel.
    pub(crate) fn show_tool_groups(&mut self, panel: &mut MaskPanel<'_>) {
        let enabled = self.enabled;
        panel.enabled(enabled, |panel| self.show_tool_groups_enabled(panel));
    }

    fn show_tool_groups_enabled(&mut self, panel: &mut MaskPanel<'_>) {
        // silx single-key actions (`_BaseMaskToolsWidget.py:664,754,767`):
        // P pencil, S polygon, Delete clear. Rectangle/ellipse share `R` in silx,
        // which Qt treats as ambiguous and never fires, so `R` is not bound.
        if !panel.ctx().egui_wants_keyboard_input() && !blocked_by_modal(panel.0) {
            let (p, s, del) = panel.ctx().input_mut(|i| {
                let n = egui::Modifiers::NONE;
                (
                    i.consume_key(n, egui::Key::P),
                    i.consume_key(n, egui::Key::S),
                    i.consume_key(n, egui::Key::Delete),
                )
            });
            if p {
                self.active_tool = MaskTool::Pencil;
            }
            if s {
                self.active_tool = MaskTool::Polygon;
            }
            if del {
                self.clear();
                self.commit();
            }
        }
        panel.group_box("Mask", |ui| {
            self.show_mask_actions(ui);
            if self.multiple_masks == MultipleMasks::Exclusive {
                let mut level = self.level;
                if level_row(ui, &mut level) {
                    self.level = level;
                }
            }
            // Overlay transparency (silx `transparencySlider` -> `_setMaskColors`,
            // _BaseMaskToolsWidget.py:554-577), routed through `set_transparency`
            // so the change clamps and re-renders the overlay LUT.
            let mut alpha = self.alpha;
            if display_rows(ui, &mut alpha) {
                self.set_transparency(alpha);
            }
        });

        panel.group_box("Draw tools", |ui| {
            self.pan_requested |= draw_tool_rows(
                ui,
                &mut self.active_tool,
                &mut self.mask_state,
                self.pan_checked,
            );
            if self.active_tool == MaskTool::Pencil {
                pencil_rows(ui, &mut self.brush_size);
            }
        });

        // The HDF5 "Select a 2D dataset" modal or overwrite question, when a
        // load/save is pending.
        #[cfg(not(target_arch = "wasm32"))]
        self.show_h5_picker(panel.ctx());
        show_mask_message(panel.ctx(), &mut self.message);
    }

    /// The silx "Mask" group's action row: load, save, undo, redo, invert,
    /// clear, clear all.
    fn show_mask_actions(&mut self, ui: &mut egui::Ui) {
        match mask_action_row(
            ui,
            self.can_undo(),
            self.can_redo(),
            self.multiple_masks == MultipleMasks::Exclusive,
        ) {
            #[cfg(not(target_arch = "wasm32"))]
            Some(MaskAction::Load) => self.load_mask_dialog(),
            #[cfg(not(target_arch = "wasm32"))]
            Some(MaskAction::Save) => self.save_mask_dialog(),
            Some(MaskAction::Undo) => {
                self.undo();
            }
            Some(MaskAction::Redo) => {
                self.redo();
            }
            Some(MaskAction::Invert) => {
                self.invert();
                self.commit();
            }
            Some(MaskAction::Clear) => {
                self.clear();
                self.commit();
            }
            Some(MaskAction::ClearAll) => {
                self.clear_all();
                self.commit();
            }
            None => {}
        }
    }

    /// The direction of the active brush before Ctrl: the pencil follows the
    /// Mask/Unmask state (silx `maskStateGroup`).
    fn brush_masks(&self) -> bool {
        self.active_tool == MaskTool::Pencil && self.mask_state
    }

    /// The effective mask/unmask direction for a draw, given the draw's base
    /// direction and whether Ctrl is held. Mirrors silx `_isMasking()`
    /// (`_BaseMaskToolsWidget.py:1175-1177`): `doMask = base`, inverted while the
    /// Control modifier is down.
    fn effective_do_mask(base: bool, ctrl: bool) -> bool {
        base ^ ctrl
    }

    /// Handle pointer interaction from the plot response to paint/erase the
    /// mask along a pencil stroke.
    ///
    /// Mirrors the silx pencil drag (`MaskToolsWidget.py:848-876`): while the
    /// primary button is held, the pointer is converted to an array cell and
    /// fed to `Self::paint_pencil_point`, which interpolates a thick line
    /// from the previous sample (so a fast drag leaves no gap) and stamps a
    /// disk at the point. Releasing the button ends the stroke
    /// (`Self::end_pencil_stroke`) so the next stroke starts fresh.
    pub fn handle_interaction(&mut self, plot_response: &PlotResponse) {
        if self.active_tool != MaskTool::Pencil {
            // Not in a drawing tool: drop any in-progress stroke so re-entering
            // a drawing tool does not connect to a stale position.
            self.end_pencil_stroke();
            return;
        }

        // silx `DrawFreeHand` (PlotInteraction.py:946-1050) paints from the
        // press itself — no drag threshold — so the raw pointer events are
        // walked in order instead of egui's click / drag classification.
        let response = &plot_response.response;
        let ctx = &response.ctx;
        let events = ctx.input(|i| i.events.clone());
        let mut active = self.stroke_active;
        let steps = pencil_steps(&events, &mut active, plot_response.transform.area, |pos| {
            ctx.layer_id_at(pos) == Some(response.layer_id)
        });
        let base_do_mask = self.brush_masks();
        for (pos, finished) in steps {
            let (data_x, data_y) = plot_response.transform.pixel_to_data(pos);
            // Pencil masks or unmasks the current level; holding Ctrl
            // inverts the direction (silx `_isMasking()`), re-read on every
            // event. `command` is Ctrl on Windows/Linux and Cmd on macOS,
            // matching Qt's platform remap of `Qt.ControlModifier`.
            let ctrl = ctx.input(|i| i.modifiers.command);
            let do_mask = Self::effective_do_mask(base_do_mask, ctrl);
            let (cx, cy) = self.to_cell_space(data_x, data_y);
            let (row, col) = pencil_cell(cx, cy);
            self.paint_pencil_point(row, col, do_mask);
            if finished {
                // silx commits the stroke on `drawingFinished`.
                self.commit();
                self.end_pencil_stroke();
            }
        }
        self.stroke_active = active;
    }

    /// Paint one pencil sample at array cell `(row, col)`, interpolating
    /// from the previous sample of the current stroke so a fast drag leaves no
    /// gap.
    ///
    /// Mirrors the silx pencil drag body (`MaskToolsWidget.py:856-870`): when
    /// the cell differs from the last one, draw a thick Bresenham line from the
    /// previous sample (silx `updateLine`, width = brush size) — skipped on the
    /// first sample — then a disk of radius `brush_size / 2` at the point (silx
    /// `updateDisk`). `do_mask` masks (pencil) or unmasks the current level. Both go through [`Self::update_line`] / [`Self::update_disk`],
    /// so on-plot painting shares one faithful implementation with the shape
    /// tools instead of an inline brush.
    fn paint_pencil_point(&mut self, row: i64, col: i64, do_mask: bool) {
        if self.last_pencil_pos == Some((row, col)) {
            return;
        }
        let level = self.level;
        if let Some((last_row, last_col)) = self.last_pencil_pos {
            self.update_line(
                level,
                (last_row, last_col),
                (row, col),
                self.brush_size as i64,
                do_mask,
            );
        }
        self.update_disk(level, row, col, self.brush_size as f32 / 2.0, do_mask);
        self.last_pencil_pos = Some((row, col));
    }

    /// End the current pencil stroke so the next painted sample starts a fresh
    /// line. Mirrors silx resetting `_lastPencilPos` to `None` on
    /// `drawingFinished`.
    fn end_pencil_stroke(&mut self) {
        self.last_pencil_pos = None;
        self.stroke_active = false;
    }

    /// Drop any in-progress on-plot shape draw, so re-entering a shape tool
    /// starts a fresh shape (silx resets the draw when the mode changes). Called
    /// by the caller when the active tool is not a shape draw.
    pub(crate) fn cancel_shape_draw(&mut self) {
        self.shape_draw = None;
    }

    /// The in-progress shape-draw state machine, for rubber-band preview
    /// rendering by the caller, or `None` when no shape draw is armed.
    pub(crate) fn shape_draw(&self) -> Option<&DrawState> {
        self.shape_draw.as_ref().map(ShapeDraw::state)
    }

    /// Drive the on-plot shape draw (rectangle / ellipse / polygon) from the
    /// plot pointer, mirroring silx `MaskToolsWidget._plotDrawEvent` for the
    /// shape draw modes: feed the draw state machine with this frame's pointer,
    /// and on `drawingFinished` convert the data-space shape to array cells and
    /// mask the current level ([`Self::fill_from_draw`]), then re-arm a fresh
    /// machine for the next shape (silx's continuous draw). A no-op when the
    /// active tool is not a shape draw ([`MaskTool::draw_mode`]).
    pub(crate) fn handle_shape_draw(&mut self, plot_response: &PlotResponse) {
        let Some(mode) = self.active_tool.draw_mode() else {
            self.shape_draw = None;
            return;
        };
        let arming = (mode, self.level, self.alpha, self.current_mask_color());
        let events = ShapeDraw::drive(&mut self.shape_draw, arming, plot_response);
        for event in &events {
            let DrawEvent::Finished { params, .. } = event else {
                continue;
            };
            // Shape draws follow the Mask/Unmask state, inverted while Ctrl is
            // held at the finish (silx `_isMasking()`). `command` is Ctrl on
            // Windows/Linux and Cmd on macOS, matching Qt's `Qt.ControlModifier`.
            let ctrl = plot_response.response.ctx.input(|i| i.modifiers.command);
            let do_mask = Self::effective_do_mask(self.mask_state, ctrl);
            self.fill_from_draw(params, do_mask);
        }
    }

    /// Drive the active drawing tool from the plot pointer and paint its live
    /// cursor preview — the standalone-complete entry point for wiring this
    /// widget onto a bare [`Plot2D`], so a caller gets the full tool set without
    /// reaching for the crate-internal shape-draw / preview pieces.
    ///
    /// Dispatches on the active tool: pencil brush strokes
    /// ([`Self::handle_interaction`]), rectangle / ellipse / polygon shape draws
    /// (`Self::handle_shape_draw`), each with the matching cursor preview
    /// (silx `MaskToolsWidget._plotDrawEvent`). The caller still calls
    /// [`Self::apply`] afterwards to upload the overlay. Put the plot in
    /// [`crate::PlotInteractionMode::MaskDraw`] so the
    /// primary drag is reserved for drawing rather than pan / zoom / box-select.
    pub fn handle_draw(&mut self, ui: &egui::Ui, plot_response: &PlotResponse) {
        if !self.enabled {
            return;
        }
        match self.active_tool {
            MaskTool::Pencil => {
                // Leaving a shape tool: drop any in-progress shape so it does not
                // resume if the user switches back.
                self.cancel_shape_draw();
                self.handle_interaction(plot_response);
                self.paint_brush_preview(ui, plot_response);
            }
            MaskTool::Rectangle | MaskTool::Polygon | MaskTool::Ellipse => {
                self.handle_shape_draw(plot_response);
                self.paint_shape_preview(ui, plot_response);
            }
            MaskTool::None => {
                // No tool: end any in-progress brush stroke (handle_interaction
                // does this for a non-brush tool) and drop any shape draw.
                self.cancel_shape_draw();
                self.handle_interaction(plot_response);
            }
        }
    }

    /// Paint the pencil preview of `brush_size` image pixels at the cursor in
    /// the current level's colour (`_activePencilMode`,
    /// _BaseMaskToolsWidget.py:1157-1166), through [`paint_pencil_preview`].
    /// The placement scale is the active image's (silx `_scale`), the one
    /// `updatePencilShape` reads. A no-op unless the pencil is active.
    ///
    /// Shared by the standalone [`Self::handle_draw`] and
    /// [`crate::widget::high_level::ImageView`].
    pub(crate) fn paint_brush_preview(&self, ui: &egui::Ui, plot_response: &PlotResponse) {
        if self.active_tool != MaskTool::Pencil {
            return;
        }
        paint_pencil_preview(
            ui,
            plot_response,
            self.stroke_active,
            f64::from(self.brush_size),
            self.scale,
            self.current_mask_color(),
            "mask-brush-preview",
        );
    }

    /// Paint the in-progress shape-draw rubber band (rectangle / ellipse /
    /// polygon) in the current level's colour on a foreground layer clipped to
    /// the data area, as silx draws it in `getCurrentMaskColor()`
    /// (_BaseMaskToolsWidget.py:1126-1147). A no-op when no shape draw is in
    /// progress.
    ///
    /// The single owner of the shape-preview render, shared by the standalone
    /// [`Self::handle_draw`] and [`crate::widget::high_level::ImageView`].
    pub(crate) fn paint_shape_preview(&self, ui: &egui::Ui, plot_response: &PlotResponse) {
        let Some(draw) = self.shape_draw() else {
            return;
        };
        let style = SelectionStyle::new(FillMode::Hatch, self.current_mask_color());
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("mask-shape-preview"),
            ))
            .with_clip_rect(plot_response.transform.area);
        paint_draw_preview(
            &painter,
            plot_response.response.rect,
            &plot_response.transform,
            draw,
            style,
        );
    }

    /// Apply a finished draw shape to the current level, converting its
    /// data-space parameters to array cells exactly as silx
    /// `MaskToolsWidget._plotDrawEvent` does with origin 0 / scale 1 (data ==
    /// cell; silx `int()` / `astype(int64)` truncate toward zero), then commit
    /// the result to the undo history. `do_mask` masks the current level when
    /// `true` and unmasks it when `false`, mirroring silx `_isMasking()` (the
    /// Mask/Unmask state inverted by Ctrl), resolved by the caller.
    fn fill_from_draw(&mut self, params: &DrawParams, do_mask: bool) {
        let level = self.level;
        match params {
            DrawParams::Rectangle {
                x,
                y,
                width,
                height,
            } => {
                let (cx, cy) = self.to_cell_space(*x, *y);
                let (mut row, mut col, h, w) =
                    rect_params_to_cells(cx, cy, *width / self.scale.0, *height / self.scale.1);
                // A flipped axis puts the rectangle's min corner on its
                // highest cell (silx `if sy < 0: row -= height`).
                if self.scale.1 < 0.0 {
                    row -= h;
                }
                if self.scale.0 < 0.0 {
                    col -= w;
                }
                self.update_rectangle(level, row, col, h, w, do_mask);
            }
            DrawParams::Ellipse { center, semi_axes } => {
                let center = self.to_cell_space(center.0, center.1);
                let semi_axes = (semi_axes.0 / self.scale.0, semi_axes.1 / self.scale.1);
                let (crow, ccol, radius_r, radius_c) = ellipse_params_to_cells(center, semi_axes);
                self.update_ellipse(level, crow, ccol, radius_r, radius_c, do_mask);
            }
            DrawParams::Polygon { vertices } => {
                let vertices: Vec<(f64, f64)> = vertices
                    .iter()
                    .map(|&(x, y)| self.to_cell_space(x, y))
                    .collect();
                let cells = polygon_vertices_to_cells(&vertices);
                self.update_polygon(level, &cells, do_mask);
            }
            // Other shapes (line / h-line / v-line / freehand / point) are not
            // mask draw modes (gated by `MaskTool::draw_mode`, so only the wired
            // shapes can reach here).
            _ => return,
        }
        self.commit();
    }

    // Drawing operations on the level buffer, mirroring silx ImageMask.

    /// Mask (`mask = true`) or unmask a rectangle at the current level.
    ///
    /// Mirrors silx `ImageMask.updateRectangle` (gui/plot/MaskToolsWidget.py):
    /// the rectangle spans rows `row..=row + height` and columns
    /// `col..=col + width` (both endpoints inclusive). Pixels outside the
    /// image are clipped; when `mask` is false only pixels already at `level`
    /// are cleared.
    pub fn update_rectangle(
        &mut self,
        level: u8,
        row: i64,
        col: i64,
        height: i64,
        width: i64,
        mask: bool,
    ) {
        // Rectangle entirely above/left of the image: avoid negative indices.
        if row + height <= 0 || col + width <= 0 {
            return;
        }
        let img_w = self.width as i64;
        let img_h = self.height as i64;

        let row_start = row.max(0);
        let col_start = col.max(0);
        // silx slices [start : row + height + 1], clipped to the image bounds.
        let row_end = (row + height + 1).min(img_h);
        let col_end = (col + width + 1).min(img_w);

        for r in row_start..row_end {
            for c in col_start..col_end {
                let idx = (r as usize) * (self.width as usize) + (c as usize);
                self.set_or_clear(idx, level, mask);
            }
        }
        self.mask_changed();
    }

    /// Mask or unmask the interior of a polygon at the current level.
    ///
    /// Mirrors silx `ImageMask.updatePolygon`: the polygon interior is filled
    /// via [`polygon_fill_mask`], then masked/unmasked.
    pub fn update_polygon(&mut self, level: u8, vertices: &[(i64, i64)], mask: bool) {
        let fill = polygon_fill_mask(vertices, self.height, self.width);
        for (idx, &inside) in fill.iter().enumerate() {
            if inside {
                self.set_or_clear(idx, level, mask);
            }
        }
        self.mask_changed();
    }

    /// Mask or unmask the given `(row, col)` points at the current level.
    ///
    /// Mirrors silx `ImageMask.updatePoints`: out-of-bounds points are
    /// dropped; when `mask` is false only pixels already at `level` are
    /// cleared.
    pub fn update_points(&mut self, level: u8, rows: &[i64], cols: &[i64], mask: bool) {
        let img_w = self.width as i64;
        let img_h = self.height as i64;
        for (&r, &c) in rows.iter().zip(cols.iter()) {
            if r >= 0 && c >= 0 && r < img_h && c < img_w {
                let idx = (r as usize) * (self.width as usize) + (c as usize);
                self.set_or_clear(idx, level, mask);
            }
        }
        self.mask_changed();
    }

    /// Mask or unmask a disk of the given radius at the current level.
    ///
    /// Mirrors silx `ImageMask.updateDisk` (`circle_fill` then `updatePoints`).
    pub fn update_disk(&mut self, level: u8, crow: i64, ccol: i64, radius: f32, mask: bool) {
        let (rows, cols) = circle_fill(crow, ccol, radius);
        self.update_points(level, &rows, &cols, mask);
    }

    /// Mask or unmask an ellipse at the current level.
    ///
    /// Mirrors silx `ImageMask.updateEllipse` (`ellipse_fill` then
    /// `updatePoints`).
    pub fn update_ellipse(
        &mut self,
        level: u8,
        crow: i64,
        ccol: i64,
        radius_r: f32,
        radius_c: f32,
        mask: bool,
    ) {
        let (rows, cols) = ellipse_fill(crow, ccol, radius_r, radius_c);
        self.update_points(level, &rows, &cols, mask);
    }

    /// Mask or unmask a thickened Bresenham line at the given level.
    ///
    /// Mirrors silx `ImageMask.updateLine` (gui/plot/MaskToolsWidget.py:261):
    /// `shapes.draw_line` then `updatePoints`. `from`/`to` are `(row, col)`
    /// endpoints, both inclusive, and the line is thickened to `width` pixels.
    pub fn update_line(
        &mut self,
        level: u8,
        from: (i64, i64),
        to: (i64, i64),
        width: i64,
        mask: bool,
    ) {
        let (rows, cols) = line_coords(from.0, from.1, to.0, to.1, width);
        self.update_points(level, &rows, &cols, mask);
    }

    /// Draw a thickened pencil line between two `(col, row)` cells at the
    /// current level, filling every cell the line crosses so a fast drag
    /// leaves no gaps.
    ///
    /// Mirrors the silx pencil drag path (`MaskToolsWidget.py:849-876`
    /// `updateLine` when `lastPencilPos != current`): a Bresenham line at the
    /// current pencil width. Coordinates are `(x, y) = (col, row)` to match the
    /// plot's data-coordinate ordering; `width` is the brush width in pixels.
    /// Always masks (sets the current level); use [`update_line`] with
    /// `mask = false` to unmask.
    ///
    /// [`update_line`]: Self::update_line
    pub fn draw_line(&mut self, from: (i32, i32), to: (i32, i32), width: u32) {
        let (col0, row0) = (from.0 as i64, from.1 as i64);
        let (col1, row1) = (to.0 as i64, to.1 as i64);
        self.update_line(
            self.level,
            (row0, col0),
            (row1, col1),
            width.max(1) as i64,
            true,
        );
    }

    /// Mask/unmask pixels selected by a boolean stencil at the current level.
    ///
    /// Mirrors silx `BaseMask.updateStencil`: when `mask` is true, every
    /// stencil pixel is set to `level`; otherwise only pixels already at
    /// `level` and inside the stencil are cleared. `stencil` is row-major and
    /// must be the same length as the mask.
    pub fn update_stencil(&mut self, level: u8, stencil: &[bool], mask: bool) {
        for (idx, &selected) in stencil.iter().enumerate() {
            if selected {
                self.set_or_clear(idx, level, mask);
            }
        }
        self.mask_changed();
    }

    /// Mask/unmask pixels whose `data` value is below `threshold`.
    ///
    /// Mirrors silx `BaseMask.updateBelowThreshold` (`data < threshold`).
    pub fn update_below_threshold(&mut self, level: u8, data: &[f64], threshold: f64, mask: bool) {
        let stencil: Vec<bool> = data.iter().map(|&v| v < threshold).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask/unmask pixels whose `data` value is within `[min, max]`.
    ///
    /// Mirrors silx `BaseMask.updateBetweenThresholds`
    /// (`min <= data <= max`, both bounds inclusive).
    pub fn update_between_thresholds(
        &mut self,
        level: u8,
        data: &[f64],
        min: f64,
        max: f64,
        mask: bool,
    ) {
        let stencil: Vec<bool> = data.iter().map(|&v| min <= v && v <= max).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask/unmask pixels whose `data` value is above `threshold`.
    ///
    /// Mirrors silx `BaseMask.updateAboveThreshold` (`data > threshold`).
    pub fn update_above_threshold(&mut self, level: u8, data: &[f64], threshold: f64, mask: bool) {
        let stencil: Vec<bool> = data.iter().map(|&v| v > threshold).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask `data` by `threshold` at the current level (silx `_maskBtnClicked`).
    pub fn update_threshold(&mut self, data: &[f64], threshold: Threshold) {
        match threshold {
            Threshold::Below(min) => self.update_below_threshold(self.level, data, min, true),
            Threshold::Between(min, max) => {
                self.update_between_thresholds(self.level, data, min, max, true)
            }
            Threshold::Above(max) => self.update_above_threshold(self.level, data, max, true),
        }
    }

    /// Mask every pixel whose `data` value is not finite (NaN or +/-infinity)
    /// at the current level.
    ///
    /// Mirrors silx `_BaseMaskToolsWidget.updateNotFinite`
    /// (gui/plot/_BaseMaskToolsWidget.py:296-304):
    /// `updateStencil(level, ~numpy.isfinite(values))`. Finite values are left
    /// untouched. `data` is row-major and must be the same length as the mask.
    pub fn mask_not_finite(&mut self, data: &[f64]) {
        let stencil: Vec<bool> = data.iter().map(|&v| !v.is_finite()).collect();
        self.update_stencil(self.level, &stencil, true);
    }

    /// Set pixel `idx` to `level` (mask) or clear it to 0 if it currently
    /// holds `level` (unmask). Mirrors the silx mask/unmask branch shared by
    /// the update operations.
    fn set_or_clear(&mut self, idx: usize, level: u8, mask: bool) {
        if mask {
            self.mask[idx] = level;
        } else if self.mask[idx] == level {
            self.mask[idx] = 0;
        }
    }

    /// Write the current mask as a 2D `uint8` NumPy `.npy` array.
    ///
    /// Mirrors silx `MaskToolsWidget.save(filename, "npy")` (`numpy.save` of
    /// the `uint8` mask, gui/plot/MaskToolsWidget.py:122-126). The array shape
    /// is `(height, width)` in C (row-major) order; for `uint8` the byte order
    /// is irrelevant (`descr: '|u1'`).
    pub fn write_npy(&self, w: &mut impl Write) -> io::Result<()> {
        write_npy_u8(w, self.height, self.width, &self.mask)
    }

    /// Read a 2D `uint8` `.npy` mask and apply it, cropping or padding to the
    /// current image geometry.
    ///
    /// Mirrors silx `MaskToolsWidget.load(filename)` for the npy branch
    /// (gui/plot/MaskToolsWidget.py:600-628) feeding `setSelectionMask`
    /// (lines 350-368): if the loaded shape matches the current image it is
    /// used as-is, otherwise it is cropped/padded into a zero buffer of the
    /// current shape (`resizedMask[:h, :w] = mask[:h, :w]`). The mask is
    /// committed to the undo history. Returns the [`MaskResize`] when the
    /// loaded shape differed from the current image (silx raises
    /// `RuntimeWarning`).
    pub fn read_npy(&mut self, r: impl Read) -> io::Result<Option<MaskResize>> {
        let (height, width, data) = read_npy_u8(r)?;
        Ok(self.apply_loaded_mask(height, width, data))
    }

    /// Apply a freshly-loaded 2D `uint8` mask through
    /// [`set_selection_mask`](Self::set_selection_mask), as silx `load` does
    /// (so `Single` mode and the "unchanged, do nothing" rule apply).
    ///
    /// Shared by every file-format loader ([`read_npy`](Self::read_npy),
    /// [`read_edf`](Self::read_edf), [`read_tiff`](Self::read_tiff)). Returns
    /// the [`MaskResize`] when the loaded shape differed from the current image
    /// (silx raises `RuntimeWarning`).
    fn apply_loaded_mask(&mut self, height: u32, width: u32, data: Vec<u8>) -> Option<MaskResize> {
        let to = self.set_selection_mask(Some(&data), height, width)?;
        let from = (height, width);
        (to != from).then_some(MaskResize { from, to })
    }

    /// Store `data` (`height` x `width`) as the mask, cropping or padding it
    /// to the current image geometry, and commit it to the undo history.
    ///
    /// Single owner of silx's crop/pad rule (`resizedMask[:h, :w] =
    /// mask[:h, :w]`, gui/plot/MaskToolsWidget.py:350-368).
    fn store_selection_mask(&mut self, height: u32, width: u32, data: Vec<u8>) {
        if height != self.height || width != self.width {
            // silx crop/pad: zero buffer of current shape, copy the overlap.
            let mut buf = vec![0u8; (self.width as usize) * (self.height as usize)];
            let copy_h = self.height.min(height) as usize;
            let copy_w = self.width.min(width) as usize;
            for row in 0..copy_h {
                let dst = row * self.width as usize;
                let src = row * width as usize;
                buf[dst..dst + copy_w].copy_from_slice(&data[src..src + copy_w]);
            }
            self.mask = buf;
        } else {
            self.mask = data;
        }
        self.commit();
        self.mask_changed();
    }

    /// Write the current mask as an ESRF Data Format (EDF) stream.
    ///
    /// Mirrors silx `MaskToolsWidget.save(filename, "edf")` (the fabio
    /// `edfimage` writer) for the `uint8` mask; the byte format lives in the
    /// single-owner codec [`crate::render::save::encode_mask_edf`].
    pub fn write_edf(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&crate::render::save::encode_mask_edf(
            self.height,
            self.width,
            &self.mask,
        ))
    }

    /// Read a 2D `uint8` EDF mask and apply it, cropping or padding to the
    /// current image geometry (silx `MaskToolsWidget.load`, EDF branch).
    ///
    /// Returns the [`MaskResize`] when the loaded shape differed from the
    /// current image. Decoded by the
    /// single-owner codec [`crate::render::save::decode_mask_edf`].
    pub fn read_edf(&mut self, mut r: impl Read) -> io::Result<Option<MaskResize>> {
        let mut bytes = Vec::new();
        r.read_to_end(&mut bytes)?;
        let (height, width, data) = crate::render::save::decode_mask_edf(&bytes)?;
        Ok(self.apply_loaded_mask(height, width, data))
    }

    /// Write the current mask as a single-page grayscale TIFF stream.
    ///
    /// Mirrors silx `MaskToolsWidget.save(filename, "tif")` (fabio / `tifffile`)
    /// for the `uint8` mask; the byte format lives in the single-owner codec
    /// [`crate::render::save::encode_mask_tiff`].
    pub fn write_tiff(&self, w: &mut impl Write) -> io::Result<()> {
        let bytes = crate::render::save::encode_mask_tiff(self.height, self.width, &self.mask)?;
        w.write_all(&bytes)
    }

    /// Read a 2D `uint8` TIFF mask and apply it, cropping or padding to the
    /// current image geometry (silx `MaskToolsWidget.load`, TIFF branch).
    ///
    /// Returns the [`MaskResize`] when the loaded shape differed from the
    /// current image. Decoded by the
    /// single-owner codec [`crate::render::save::decode_mask_tiff`].
    pub fn read_tiff(&mut self, mut r: impl Read) -> io::Result<Option<MaskResize>> {
        let mut bytes = Vec::new();
        r.read_to_end(&mut bytes)?;
        let (height, width, data) = crate::render::save::decode_mask_tiff(&bytes)?;
        Ok(self.apply_loaded_mask(height, width, data))
    }

    /// Write the current mask as an Andy Hammersley fit2d `.msk` stream.
    ///
    /// Mirrors silx `MaskToolsWidget.save(filename, "msk")` (via fabio
    /// `Fit2dMaskImage`); the byte format lives in the single-owner codec
    /// [`crate::render::save::encode_mask_msk`]. fit2d masks are **binary**: every
    /// non-zero mask level is written as a set bit, so multi-level information is
    /// collapsed to masked/unmasked (faithful to fabio writing `data != 0`).
    pub fn write_msk(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&crate::render::save::encode_mask_msk(
            self.height,
            self.width,
            &self.mask,
        ))
    }

    /// Read a fit2d `.msk` mask and apply it, cropping or padding to the current
    /// image geometry (silx `MaskToolsWidget.load`, msk branch via fabio).
    ///
    /// The loaded mask is binary (`1` where masked). Returns the [`MaskResize`]
    /// when the loaded shape differed from the current image. Decoded by the
    /// single-owner codec
    /// [`crate::render::save::decode_mask_msk`].
    pub fn read_msk(&mut self, mut r: impl Read) -> io::Result<Option<MaskResize>> {
        let mut bytes = Vec::new();
        r.read_to_end(&mut bytes)?;
        let (height, width, data) = crate::render::save::decode_mask_msk(&bytes)?;
        Ok(self.apply_loaded_mask(height, width, data))
    }

    /// Save the current mask to a `.npy` file.
    ///
    /// File wrapper over [`write_npy`](Self::write_npy); see it for the format.
    pub fn save_npy(&self, path: impl AsRef<std::path::Path>) -> io::Result<()> {
        let path = path.as_ref();
        let file = std::fs::File::create(path).map_err(unwritable)?;
        let mut writer = io::BufWriter::new(file);
        self.write_npy(&mut writer).map_err(unwritable)?;
        writer.flush().map_err(unwritable)?;
        self.push_event(MaskEvent::Saved(path.to_path_buf()));
        Ok(())
    }

    /// Load a mask from a `.npy` file, cropping/padding to the current image.
    ///
    /// File wrapper over [`read_npy`](Self::read_npy); returns the
    /// [`MaskResize`] when the loaded shape differed from the current image.
    pub fn load_npy(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> io::Result<Option<MaskResize>> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        let reader = io::BufReader::new(file);
        let resized = self.read_npy(reader)?;
        self.finish_load(path, resized);
        Ok(resized)
    }

    /// Save the current mask to a `.npy` file at the given in-app path string
    /// (silx `MaskToolsWidget.save(filename, "npy")`).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. The `.npy` bytes are produced by the single-owner codec
    /// [`crate::render::save::encode_mask_npy`].
    pub fn save_mask_npy(&self, path: &str) -> io::Result<()> {
        self.save_npy(path)
    }

    /// Load a mask from a `.npy` file at the given in-app path string, cropping
    /// or padding to the current image geometry (silx
    /// `MaskToolsWidget.load(filename)`, npy branch).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. Returns the [`MaskResize`] when the loaded shape differed
    /// from the current image. The bytes are decoded by the
    /// single-owner codec [`crate::render::save::decode_mask_npy`].
    pub fn load_mask_npy(&mut self, path: &str) -> io::Result<Option<MaskResize>> {
        self.load_npy(path)
    }

    /// Save the current mask to an `.edf` file.
    ///
    /// File wrapper over [`write_edf`](Self::write_edf); see it for the format.
    pub fn save_edf(&self, path: impl AsRef<std::path::Path>) -> io::Result<()> {
        let path = path.as_ref();
        let file = std::fs::File::create(path)?;
        let mut writer = io::BufWriter::new(file);
        self.write_edf(&mut writer)?;
        writer.flush()?;
        self.push_event(MaskEvent::Saved(path.to_path_buf()));
        Ok(())
    }

    /// Load a mask from an `.edf` file, cropping/padding to the current image.
    ///
    /// File wrapper over [`read_edf`](Self::read_edf); returns the
    /// [`MaskResize`] when the loaded shape differed from the current image.
    pub fn load_edf(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> io::Result<Option<MaskResize>> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        let reader = io::BufReader::new(file);
        let resized = self.read_edf(reader)?;
        self.finish_load(path, resized);
        Ok(resized)
    }

    /// Save the current mask to an `.edf` file at the given in-app path string
    /// (silx `MaskToolsWidget.save(filename, "edf")`).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. The EDF bytes are produced by the single-owner codec
    /// [`crate::render::save::encode_mask_edf`].
    pub fn save_mask_edf(&self, path: &str) -> io::Result<()> {
        self.save_edf(path)
    }

    /// Load a mask from an `.edf` file at the given in-app path string, cropping
    /// or padding to the current image geometry (silx
    /// `MaskToolsWidget.load(filename)`, EDF branch).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. Returns the [`MaskResize`] when the loaded shape differed
    /// from the current image. The bytes are decoded by the single-owner codec
    /// [`crate::render::save::decode_mask_edf`].
    pub fn load_mask_edf(&mut self, path: &str) -> io::Result<Option<MaskResize>> {
        self.load_edf(path)
    }

    /// Save the current mask to a `.tif`/`.tiff` file.
    ///
    /// File wrapper over [`write_tiff`](Self::write_tiff); see it for the format.
    pub fn save_tiff(&self, path: impl AsRef<std::path::Path>) -> io::Result<()> {
        let path = path.as_ref();
        let file = std::fs::File::create(path)?;
        let mut writer = io::BufWriter::new(file);
        self.write_tiff(&mut writer)?;
        writer.flush()?;
        self.push_event(MaskEvent::Saved(path.to_path_buf()));
        Ok(())
    }

    /// Load a mask from a `.tif`/`.tiff` file, cropping/padding to the current
    /// image.
    ///
    /// File wrapper over [`read_tiff`](Self::read_tiff); returns the
    /// [`MaskResize`] when the loaded shape differed from the current image.
    pub fn load_tiff(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> io::Result<Option<MaskResize>> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        let reader = io::BufReader::new(file);
        let resized = self.read_tiff(reader)?;
        self.finish_load(path, resized);
        Ok(resized)
    }

    /// Save the current mask to a TIFF file at the given in-app path string
    /// (silx `MaskToolsWidget.save(filename, "tif")`).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. The TIFF bytes are produced by the single-owner codec
    /// [`crate::render::save::encode_mask_tiff`].
    pub fn save_mask_tiff(&self, path: &str) -> io::Result<()> {
        self.save_tiff(path)
    }

    /// Load a mask from a TIFF file at the given in-app path string, cropping or
    /// padding to the current image geometry (silx `MaskToolsWidget.load`, TIFF
    /// branch).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native
    /// file dialog. Returns the [`MaskResize`] when the loaded shape differed
    /// from the current image. The bytes are decoded by the single-owner codec
    /// [`crate::render::save::decode_mask_tiff`].
    pub fn load_mask_tiff(&mut self, path: &str) -> io::Result<Option<MaskResize>> {
        self.load_tiff(path)
    }

    /// Save the current mask to a fit2d `.msk` file.
    ///
    /// File wrapper over [`write_msk`](Self::write_msk); see it for the (binary)
    /// format.
    pub fn save_msk(&self, path: impl AsRef<std::path::Path>) -> io::Result<()> {
        let path = path.as_ref();
        let file = std::fs::File::create(path).map_err(unwritable)?;
        let mut writer = io::BufWriter::new(file);
        self.write_msk(&mut writer).map_err(unwritable)?;
        writer.flush().map_err(unwritable)?;
        self.push_event(MaskEvent::Saved(path.to_path_buf()));
        Ok(())
    }

    /// Load a mask from a fit2d `.msk` file, cropping/padding to the current image.
    ///
    /// File wrapper over [`read_msk`](Self::read_msk); returns the
    /// [`MaskResize`] when the loaded shape differed from the current image.
    pub fn load_msk(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> io::Result<Option<MaskResize>> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        let reader = io::BufReader::new(file);
        let resized = self.read_msk(reader)?;
        self.finish_load(path, resized);
        Ok(resized)
    }

    /// Save the current mask to a fit2d `.msk` file at the given in-app path string
    /// (silx `MaskToolsWidget.save(filename, "msk")`). Thin shim over
    /// [`save_msk`](Self::save_msk).
    pub fn save_mask_msk(&self, path: &str) -> io::Result<()> {
        self.save_msk(path)
    }

    /// Load a mask from a fit2d `.msk` file at the given in-app path string,
    /// cropping or padding to the current image geometry (silx
    /// `MaskToolsWidget.load`, msk branch). Thin shim over
    /// [`load_msk`](Self::load_msk).
    pub fn load_mask_msk(&mut self, path: &str) -> io::Result<Option<MaskResize>> {
        self.load_msk(path)
    }

    /// Save the current mask to an HDF5 file, into a dataset named `mask`.
    ///
    /// Mirrors silx `MaskToolsWidget.save(filename, "h5")` →
    /// `_saveToHdf5` (gui/plot/MaskToolsWidget.py:128-174). silx prompts for the
    /// dataset path via its "Select a 2D dataset" dialog; this writes to the
    /// fixed default `mask` (the interactive dataset picker is the remaining
    /// Qt-specific gap — the selection *mechanism*, enumerating and reading a
    /// chosen dataset, is ported as [`mask_datasets`](Self::mask_datasets) /
    /// [`load_h5_dataset`](Self::load_h5_dataset)).
    ///
    /// HDF5 is a random-access container, not a byte stream, so this takes a path
    /// rather than `impl Write`. Backed by the pure-Rust `rust-hdf5` crate;
    /// faithful to silx's `h5py.File(filename, "a")` open mode — an existing file
    /// is appended to (its other datasets preserved, the `mask` dataset
    /// overwritten), a missing file is created.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_h5(&self, path: impl AsRef<std::path::Path>) -> io::Result<()> {
        self.save_h5_dataset(path, "mask")
    }

    /// Load a mask from the first 2D dataset of an HDF5 file, cropping/padding to
    /// the current image geometry (silx `MaskToolsWidget.load`, HDF5 branch →
    /// `_loadFromHdf5`).
    ///
    /// When the file holds several 2D datasets, the first by sorted path is used;
    /// enumerate with [`mask_datasets`](Self::mask_datasets) and call
    /// [`load_h5_dataset`](Self::load_h5_dataset) to choose explicitly. Returns
    /// the [`MaskResize`] when the loaded shape differed from the current
    /// image. Backed by the pure-Rust `rust-hdf5` crate.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_h5(&mut self, path: impl AsRef<std::path::Path>) -> io::Result<Option<MaskResize>> {
        let (height, width, data) = crate::render::save::read_mask_hdf5_auto(path.as_ref())?;
        let resized = self.apply_loaded_mask(height, width, data);
        self.finish_load(path.as_ref(), resized);
        Ok(resized)
    }

    /// Load a mask from the named 2D dataset `data_path` of an HDF5 file
    /// (silx `_loadFromHdf5` with an explicit `_selectDataset` choice).
    ///
    /// The explicit-selection counterpart of [`load_h5`](Self::load_h5); pair with
    /// [`mask_datasets`](Self::mask_datasets) to present the available datasets.
    /// Returns the [`MaskResize`] when the loaded shape differed from the
    /// current image.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_h5_dataset(
        &mut self,
        path: impl AsRef<std::path::Path>,
        data_path: &str,
    ) -> io::Result<Option<MaskResize>> {
        let (height, width, data) = crate::render::save::read_mask_hdf5(path.as_ref(), data_path)?;
        let resized = self.apply_loaded_mask(height, width, data);
        self.finish_load(path.as_ref(), resized);
        Ok(resized)
    }

    /// List the full paths of every 2D dataset in an HDF5 file (the choices silx's
    /// "Select a 2D dataset" dialog would offer for load/save).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mask_datasets(&self, path: impl AsRef<std::path::Path>) -> io::Result<Vec<String>> {
        crate::render::save::list_mask_datasets_hdf5(path.as_ref())
    }

    /// Save the current mask to a named 2D dataset of an HDF5 file (silx
    /// `_saveToHdf5` with an explicit `_selectDataset` choice).
    ///
    /// The explicit-name counterpart of [`save_h5`](Self::save_h5) (which always
    /// uses `mask`); used by the "Select a 2D dataset" save picker. Faithful to
    /// silx's "a" append mode via [`write_mask_hdf5`](crate::render::save::write_mask_hdf5).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_h5_dataset(
        &self,
        path: impl AsRef<std::path::Path>,
        data_path: &str,
    ) -> io::Result<()> {
        crate::render::save::write_mask_hdf5(
            path.as_ref(),
            data_path,
            self.height,
            self.width,
            &self.mask,
        )?;
        self.push_event(MaskEvent::Saved(path.as_ref().to_path_buf()));
        Ok(())
    }

    /// Open the HDF5 "Select a 2D dataset" picker for a load (silx
    /// `_loadFromHdf5` → `_selectDataset(LoadMode)`).
    ///
    /// Enumerates the file's 2D datasets and parks a load picker; the actual read
    /// happens when the modal — rendered by [`show_toolbar`](Self::show_toolbar) —
    /// is confirmed. The [`load_mask_dialog`](Self::load_mask_dialog) HDF5 branch
    /// calls this after the native file picker resolves; a host can also call it
    /// directly to open the picker for a known file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn begin_h5_load(&mut self, path: std::path::PathBuf) -> io::Result<()> {
        let datasets = crate::render::save::list_mask_datasets_hdf5(&path)?;
        self.pending_h5 = Some(H5Pending::Pick(H5DatasetPicker::for_load(path, datasets)));
        Ok(())
    }

    /// Open the HDF5 "Select a 2D dataset" picker for a save (silx `_saveToHdf5`
    /// → `_selectDataset(SaveMode)`).
    ///
    /// Shows the existing datasets (if the file already exists) as overwrite
    /// shortcuts and seeds the name to silx's default `mask`; the write happens
    /// when the modal — rendered by [`show_toolbar`](Self::show_toolbar) — is
    /// confirmed. The [`save_mask_dialog`](Self::save_mask_dialog) HDF5 branch
    /// calls this after the native file picker resolves; a host can also call it
    /// directly to open the picker for a known file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn begin_h5_save(&mut self, path: std::path::PathBuf) -> io::Result<()> {
        // A save target may not exist yet; only an existing file has datasets to
        // list (and to offer as overwrite shortcuts).
        let datasets = if path.exists() {
            crate::render::save::list_mask_datasets_hdf5(&path)?
        } else {
            Vec::new()
        };
        self.pending_h5 = Some(H5Pending::Pick(H5DatasetPicker::for_save(path, datasets)));
        Ok(())
    }

    /// Apply a confirmed HDF5 dataset pick (the modal's OK action): load from
    /// or save to the resolved dataset path and raise the outcome's box, as
    /// silx `_loadMask` / `_saveMask` do once `_selectDataset` returns. An
    /// unselectable picker ([`resolved_path`](H5DatasetPicker::resolved_path)
    /// `None`) is a no-op.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply_h5_pick(&mut self, picker: &H5DatasetPicker) {
        let Some(data_path) = picker.resolved_path() else {
            return;
        };
        match picker.mode {
            H5PickerMode::Load => {
                let loaded = self.load_h5_dataset(&picker.path, &data_path);
                self.report_load(loaded);
            }
            H5PickerMode::Save => match h5_dataset_exists(&picker.path, &data_path) {
                Ok(true) => {
                    self.pending_h5 = Some(H5Pending::ConfirmOverwrite {
                        path: picker.path.clone(),
                        data_path,
                        modal: Modal::open(),
                    });
                }
                Ok(false) => {
                    let saved = self.save_h5_dataset(&picker.path, &data_path);
                    self.report_save(&picker.path, saved);
                }
                Err(e) => self.report_save(&picker.path, Err(e)),
            },
        }
    }

    /// silx `_saveToHdf5`'s `QMessageBox.question` (MaskToolsWidget.py:
    /// 158-168): Yes replaces the dataset; No, Escape or the close button
    /// saves nothing and raises no box.
    #[cfg(not(target_arch = "wasm32"))]
    fn show_confirm_overwrite(
        &mut self,
        ctx: &egui::Context,
        path: std::path::PathBuf,
        data_path: String,
        modal: Modal,
    ) {
        let mut open = true;
        let mut answer = None;
        let window = egui::Window::new("Confirm overwrite")
            .id(egui::Id::unique("mask_confirm_overwrite"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                // No is the box's one NoRole button, which Escape presses.
                if crate::widget::print_dialog::escape_rejects(ui) {
                    answer = Some(false);
                }
                ui.label("Do you want to overwrite an existing dataset?");
                ui.horizontal(|ui| {
                    if ui.button("Yes").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("No").clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(window) = window {
            exec_message_box(ctx, modal.id(), &window.response);
        }
        match answer {
            Some(true) => {
                let saved = self.save_h5_dataset(&path, &data_path);
                self.report_save(&path, saved);
            }
            Some(false) => {}
            None if open => {
                self.pending_h5 = Some(H5Pending::ConfirmOverwrite {
                    path,
                    data_path,
                    modal,
                })
            }
            None => {}
        }
    }

    /// silx `_loadMask`'s boxes for the outcome of `load`: the Warning for a
    /// resize, the Critical for a failure.
    #[cfg(not(target_arch = "wasm32"))]
    fn report_load(&mut self, loaded: io::Result<Option<MaskResize>>) {
        self.message = match loaded {
            Ok(resize) => resize.map(MaskMessage::resized),
            Err(e) => Some(MaskMessage::load_failed(&strerror(&e))),
        };
    }

    /// silx `_saveMask`'s Critical box for a failed `save`.
    #[cfg(not(target_arch = "wasm32"))]
    fn report_save(&mut self, path: &std::path::Path, saved: io::Result<()>) {
        self.message = saved.err().map(|e| MaskMessage::save_failed(path, &e));
    }

    /// Render the HDF5 "Select a 2D dataset" modal when a pick is pending (silx
    /// `DatasetDialog`), or the overwrite question after it; a no-op otherwise.
    ///
    /// Load lists the existing datasets to choose; save adds a name field
    /// (default `mask`) with the existing datasets as overwrite shortcuts. OK
    /// closes it and applies the pick via [`apply_h5_pick`](Self::apply_h5_pick);
    /// Cancel closes it, which fails a load as silx `load` does.
    #[cfg(not(target_arch = "wasm32"))]
    fn show_h5_picker(&mut self, ctx: &egui::Context) {
        let mut picker = match self.pending_h5.take() {
            Some(H5Pending::Pick(picker)) => picker,
            Some(H5Pending::ConfirmOverwrite {
                path,
                data_path,
                modal,
            }) => {
                return self.show_confirm_overwrite(ctx, path, data_path, modal);
            }
            None => return,
        };
        // None = still open, Some(true) = OK, Some(false) = Cancel.
        let mut action: Option<bool> = None;
        let window = egui::Window::new("Select a 2D dataset")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                // `QDialog::keyPressEvent`: Escape rejects.
                if crate::widget::print_dialog::escape_rejects(ui) {
                    action = Some(false);
                }
                ui.label(match picker.mode {
                    H5PickerMode::Load => "Select a dataset",
                    H5PickerMode::Save => "Select a dataset or type a new dataset name",
                });
                if picker.datasets.is_empty() {
                    ui.weak("(no 2D datasets in this file)");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(160.0)
                        .show(ui, |ui| {
                            for ds in &picker.datasets {
                                ui.selectable_value(&mut picker.name, ds.clone(), ds);
                            }
                        });
                }
                if picker.mode == H5PickerMode::Save {
                    ui.horizontal(|ui| {
                        ui.label("Dataset:");
                        ui.text_edit_singleline(&mut picker.name);
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let can_ok = picker.resolved_path().is_some();
                    if ui.fusion_enabled(can_ok, egui::Button::new("OK")).clicked() {
                        action = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(false);
                    }
                });
            });
        if let Some(window) = window {
            // silx `_selectDataset`'s `dialog.exec()` (MaskToolsWidget.py:76).
            exec_message_box(ctx, picker.modal.id(), &window.response);
        }
        match action {
            Some(true) => self.apply_h5_pick(&picker),
            // silx `load` raises when `_loadFromHdf5` returns None
            // (MaskToolsWidget.py:618-620); `_saveToHdf5` returns quietly.
            Some(false) if picker.mode == H5PickerMode::Load => {
                self.message = Some(MaskMessage::load_failed(
                    "Could not load mask from HDF5 dataset",
                ));
            }
            Some(false) => {}
            // Still open: keep the (possibly edited) picker for the next frame.
            None => self.pending_h5 = Some(H5Pending::Pick(picker)),
        }
    }

    /// Save the current mask to an HDF5 file at the given in-app path string
    /// (silx `MaskToolsWidget.save(filename, "h5")`).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native file
    /// dialog. Thin shim over [`save_h5`](Self::save_h5).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_mask_h5(&self, path: &str) -> io::Result<()> {
        self.save_h5(path)
    }

    /// Load a mask from an HDF5 file at the given in-app path string, cropping or
    /// padding to the current image geometry (silx `MaskToolsWidget.load`, HDF5
    /// branch).
    ///
    /// Takes a plain `&str` path entered in-app rather than opening a native file
    /// dialog. Thin shim over [`load_h5`](Self::load_h5).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_mask_h5(&mut self, path: &str) -> io::Result<Option<MaskResize>> {
        self.load_h5(path)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn mask_dialog(&self, filters: &[MaskFilter]) -> rfd::FileDialog {
        filters.iter().fold(
            rfd::FileDialog::new().set_directory(self.mask_file_directory()),
            |dialog, (name, exts)| dialog.add_filter(*name, exts),
        )
    }

    /// Remember the directory of a path the user just picked (silx
    /// `_saveMask` / `_loadMask` update `maskFileDir`).
    #[cfg(not(target_arch = "wasm32"))]
    fn remember_dir(&mut self, path: &std::path::Path) {
        if let Some(dir) = path.parent() {
            self.mask_file_dir = Some(dir.to_path_buf());
        }
    }

    /// Open the native Save dialog (silx `MaskToolsWidget._saveMask`) and
    /// save to the chosen path with [`save_mask_file`](Self::save_mask_file).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_mask_dialog(&mut self) {
        if let Some(path) = self.mask_dialog(&mask_save_filters()).save_file() {
            self.save_mask_file(path);
        }
    }

    /// silx `_saveMask` once its dialog returns `chosen`: name the file by
    /// [`save_name`], replace an existing file unless HDF5 appends to it,
    /// write the mask in that filter's format (HDF5 defers to the "Select a
    /// 2D dataset" modal) and raise the Critical box for a failure.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn save_mask_file(&mut self, chosen: std::path::PathBuf) {
        let (path, kind) = save_name(chosen, &mask_save_filters());
        if !HDF5_EXTENSIONS.contains(&kind)
            && let Err(message) = remove_existing(&path)
        {
            self.message = Some(message);
            return;
        }
        self.remember_dir(&path);
        // silx `save`'s ValueError (MaskToolsWidget.py:139-140).
        let format = mask_format_for_ext(kind).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Format '{kind}' is not supported"),
            )
        });
        let saved = match format {
            Ok(MaskFileFormat::Npy) => self.save_npy(&path),
            Ok(MaskFileFormat::Edf) => self.save_edf(&path),
            Ok(MaskFileFormat::Tiff) => self.save_tiff(&path),
            Ok(MaskFileFormat::Msk) => self.save_msk(&path),
            // The write runs when the modal is confirmed (silx
            // `_selectDataset(SaveMode)`).
            Ok(MaskFileFormat::H5) => self.begin_h5_save(path.clone()),
            Err(e) => Err(e),
        };
        self.report_save(&path, saved);
    }

    /// Open the native Load dialog (silx `MaskToolsWidget._loadMask`) and
    /// load the chosen file with [`load_mask_file`](Self::load_mask_file).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_mask_dialog(&mut self) {
        if let Some(path) = self.mask_dialog(&mask_load_filters()).pick_file() {
            self.load_mask_file(path);
        }
    }

    /// silx `_loadMask` once its dialog returns `path`: load the file by
    /// extension (HDF5 through the "Select a 2D dataset" modal), cropping or
    /// padding it to the image, and raise the Warning box for a resize or the
    /// Critical box for a failure, an unsupported extension included.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn load_mask_file(&mut self, path: std::path::PathBuf) {
        self.remember_dir(&path);
        let loaded = match resolve_mask_load_format(&path) {
            Ok(MaskFileFormat::Npy) => self.load_npy(&path),
            Ok(MaskFileFormat::Edf) => self.load_edf(&path),
            Ok(MaskFileFormat::Tiff) => self.load_tiff(&path),
            Ok(MaskFileFormat::Msk) => self.load_msk(&path),
            // The read runs when the modal is confirmed (silx
            // `_selectDataset(LoadMode)`).
            Ok(MaskFileFormat::H5) => self.begin_h5_load(path).map(|()| None),
            Err(e) => Err(e),
        };
        self.report_load(loaded);
    }
}

/// A file-dialog filter: its caption and the extensions it lists.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type MaskFilter = (&'static str, Vec<&'static str>);

/// silx `_saveMask`'s file name and save kind for the name `chosen` in a Save
/// dialog with `filters`: the selected filter is the one whose extension the
/// name ends with, else the first, the dialog's default (rfd does not report
/// the filter picked); its first extension is appended unless the name ends
/// with one of its own, in any case (MaskToolsWidget.py:740-757,
/// ScatterMaskToolsWidget.py:486-491).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_name(
    chosen: std::path::PathBuf,
    filters: &[MaskFilter],
) -> (std::path::PathBuf, &'static str) {
    let name = chosen.as_os_str().to_string_lossy().to_lowercase();
    let own = filters
        .iter()
        .flat_map(|(_, exts)| exts.iter().copied())
        .find(|ext| name.ends_with(&format!(".{ext}")));
    if let Some(ext) = own {
        return (chosen, ext);
    }
    let ext = filters[0].1[0];
    let mut path = chosen.into_os_string();
    path.push(".");
    path.push(ext);
    (path.into(), ext)
}

/// silx `_HDF5_EXT_STR` / `NEXUS_HDF5_EXT`.
#[cfg(not(target_arch = "wasm32"))]
const HDF5_EXTENSIONS: [&str; 6] = ["h5", "nx5", "nxs", "hdf", "hdf5", "cxi"];

/// The Save dialog filters, in silx `_saveMask` order.
#[cfg(not(target_arch = "wasm32"))]
fn mask_save_filters() -> Vec<MaskFilter> {
    vec![
        ("EDF", vec!["edf"]),
        ("TIFF", vec!["tif"]),
        ("NumPy binary file", vec!["npy"]),
        ("HDF5", HDF5_EXTENSIONS.to_vec()),
        ("Fit2D mask", vec!["msk"]),
    ]
}

/// The Load dialog filters, in silx `_loadMask` order.
#[cfg(not(target_arch = "wasm32"))]
fn mask_load_filters() -> Vec<MaskFilter> {
    let named = vec![
        ("EDF files", vec!["edf"]),
        ("TIFF files", vec!["tif", "tiff"]),
        ("NumPy binary files", vec!["npy"]),
        ("HDF5 files", HDF5_EXTENSIONS.to_vec()),
        ("Fit2D mask files", vec!["msk"]),
    ];
    let supported = named.iter().flat_map(|(_, e)| e.iter().copied()).collect();
    std::iter::once(("All supported files", supported))
        .chain(named)
        .chain(std::iter::once(("All files", vec!["*"])))
        .collect()
}

/// The mask file formats rsplot can encode/decode — the full silx
/// `MaskToolsWidget` set: NumPy `.npy`, ESRF `.edf`, `.tif`/`.tiff`, HDF5 (via
/// the pure-Rust `rust-hdf5` crate), and Andy Hammersley fit2d `.msk` (binary).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(not(target_arch = "wasm32"))]
enum MaskFileFormat {
    Npy,
    Edf,
    Tiff,
    H5,
    Msk,
}

/// Map a (case-insensitive) file extension to its [`MaskFileFormat`], or `None`
/// for an extension rsplot cannot handle. Single owner of the extension→format
/// mapping shared by the save and load dialogs (silx dispatches the same way via
/// `os.path.splitext(filename).lower()`).
#[cfg(not(target_arch = "wasm32"))]
fn mask_format_for_ext(ext: &str) -> Option<MaskFileFormat> {
    match ext.to_ascii_lowercase().as_str() {
        "npy" => Some(MaskFileFormat::Npy),
        "edf" => Some(MaskFileFormat::Edf),
        "tif" | "tiff" => Some(MaskFileFormat::Tiff),
        // silx NEXUS_HDF5_EXT (silx/io/utils.py): .h5 .nx5 .nxs .hdf .hdf5 .cxi
        "h5" | "nx5" | "nxs" | "hdf" | "hdf5" | "cxi" => Some(MaskFileFormat::H5),
        "msk" => Some(MaskFileFormat::Msk),
        _ => None,
    }
}

/// Resolve the load format for `path` by extension; a missing or unsupported
/// extension is rejected (a file's format cannot be guessed, faithful to silx
/// `load` raising on an unknown extension).
#[cfg(not(target_arch = "wasm32"))]
fn resolve_mask_load_format(path: &std::path::Path) -> io::Result<MaskFileFormat> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // silx `load`'s RuntimeError (MaskToolsWidget.py:621-623).
    mask_format_for_ext(&ext).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Extension '{ext}' is not supported."),
        )
    })
}

/// Map each mask level through the 256-entry overlay LUT to per-pixel RGBA.
///
/// Pure index lookup `rgba[i] = lut[mask[i]]`, faithful to silx's discrete
/// mask colormap (each `uint8` level indexes the LUT exactly, with no
/// interpolation between neighbouring levels). Level 0 yields the LUT's
/// transparent entry; the selected level yields its full-alpha entry.
fn mask_overlay_rgba(mask: &[u8], lut: &[[u8; 4]; 256]) -> Vec<[u8; 4]> {
    mask.iter().map(|&level| lut[level as usize]).collect()
}

/// The z-value for the mask overlay: one layer above the active image, or the
/// silx default `1` when there is no active image.
///
/// Faithful to silx `MaskToolsWidget.py:482` (`z = activeImage.getZValue() +
/// 1`) with the no-active-image default `_z = 1` (`MaskToolsWidget.py:285`).
/// Factored out of [`MaskToolsWidget::apply`] so the rule is the single source
/// of truth and is unit-testable without a GPU (`apply` itself needs a
/// [`Plot2D`], hence a render device, so its `set_item_z` wiring is not).
fn overlay_z_value(active_image_z: Option<f32>) -> f32 {
    active_image_z.unwrap_or(0.0) + 1.0
}

/// Write a 2D `uint8` array `(height, width)` in NumPy `.npy` v1.0 format.
///
/// Thin adapter over the single-owner codec [`crate::render::save::encode_mask_npy`]
/// (which holds the byte-format details) for the streaming `impl Write` API.
fn write_npy_u8(w: &mut impl Write, height: u32, width: u32, data: &[u8]) -> io::Result<()> {
    w.write_all(&crate::render::save::encode_mask_npy(height, width, data))
}

/// Read a 2D `uint8` array from NumPy `.npy` format, returning
/// `(height, width, data)` in C (row-major) order.
///
/// Thin adapter over the single-owner codec
/// [`crate::render::save::decode_mask_npy`] for the streaming `impl Read` API:
/// the bytes are slurped into memory (mask files are small) and decoded there.
fn read_npy_u8(mut r: impl Read) -> io::Result<(u32, u32, Vec<u8>)> {
    let mut bytes = Vec::new();
    r.read_to_end(&mut bytes)?;
    crate::render::save::decode_mask_npy(&bytes)
}

/// Convert a finished rectangle draw to mask array cells `(row, col, height,
/// width)`, mirroring silx `MaskToolsWidget._plotDrawEvent`'s rectangle branch
/// (`MaskToolsWidget.py:805-825`) with origin 0 / scale 1 (data == cell):
/// `row = int(y)`, `col = int(x)`, `height = int(|height|)`,
/// `width = int(|width|)`, where silx `int()` truncates toward zero. The draw's
/// `(x, y)` is the min corner and `width`/`height` are non-negative extents
/// (`DrawParams::Rectangle`). The returned cells feed
/// [`MaskToolsWidget::update_rectangle`], which masks rows `row..=row+height`
/// and columns `col..=col+width` (silx slice `[row : row + height + 1]`).
pub(crate) fn rect_params_to_cells(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> (i64, i64, i64, i64) {
    (y as i64, x as i64, height.abs() as i64, width.abs() as i64)
}

/// Convert a pencil sample's data coordinates to the mask array cell
/// `(row, col)`, mirroring silx `MaskToolsWidget._plotDrawEvent`'s pencil
/// branch (`MaskToolsWidget.py:857-858`) with origin 0 / scale 1
/// (data == cell): `col, row = int(col), int(row)` — truncation toward zero,
/// like [`rect_params_to_cells`], NOT `floor()`. The two differ on negative
/// fractional coordinates: a stroke within one pixel outside the top/left
/// image edge anchors at 0 (edge cell) in silx, not at −1.
pub(crate) fn pencil_cell(data_x: f64, data_y: f64) -> (i64, i64) {
    (data_y as i64, data_x as i64)
}

/// Convert a finished ellipse draw to mask array parameters
/// `(crow, ccol, radius_r, radius_c)`, mirroring silx
/// `MaskToolsWidget._plotDrawEvent`'s ellipse branch
/// (`MaskToolsWidget.py:828-838`) with origin 0 / scale 1 (data == cell):
/// the `center` is cast to `int64` (`crow = int(cy)`, `ccol = int(cx)`,
/// truncating toward zero) while the radii stay floating-point (silx does *not*
/// cast `size`). `DrawParams::Ellipse` stores `semi_axes` as `(x_semi, y_semi)`
/// (`ellipse_semi_axes` returns `(x, y)`); silx maps `size[1]` (the y/row
/// semi-axis) to `radius_r` and `size[0]` (the x/col semi-axis) to `radius_c`.
/// The result feeds [`MaskToolsWidget::update_ellipse`].
pub(crate) fn ellipse_params_to_cells(
    center: (f64, f64),
    semi_axes: (f64, f64),
) -> (i64, i64, f32, f32) {
    (
        center.1 as i64,    // crow = int(center_y)
        center.0 as i64,    // ccol = int(center_x)
        semi_axes.1 as f32, // radius_r = y/row semi-axis
        semi_axes.0 as f32, // radius_c = x/col semi-axis
    )
}

/// Convert a finished polygon draw's data-space `(x, y)` vertices to mask array
/// `(row, col)` vertices, mirroring silx `MaskToolsWidget._plotDrawEvent`'s
/// polygon branch (`MaskToolsWidget.py:840-847`) with origin 0 / scale 1
/// (data == cell): `vertices.astype(int64)[:, (1, 0)]` casts each `(x, y)` to
/// `int64` (truncate toward zero) and swaps to `(row = int(y), col = int(x))`.
/// The result feeds [`MaskToolsWidget::update_polygon`] (via
/// [`polygon_fill_mask`], whose vertices are `(row, col)`).
pub(crate) fn polygon_vertices_to_cells(vertices: &[(f64, f64)]) -> Vec<(i64, i64)> {
    vertices
        .iter()
        .map(|&(x, y)| (y as i64, x as i64))
        .collect()
}

/// Return a boolean fill mask (row-major, `height * width`) that is `true`
/// for pixels inside the polygon defined by `vertices`.
///
/// Faithful port of `silx.image.shapes.polygon_fill_mask` /
/// `Polygon.make_mask` (silx image/shapes.pyx): a per-row scanline xor fill
/// adapted from <http://alienryderflex.com/polygon_fill/>. `vertices` are
/// `(row, col)` corners; the computation runs in `f32` to match silx, which
/// stores the vertices as `float32`.
pub fn polygon_fill_mask(vertices: &[(i64, i64)], height: u32, width: u32) -> Vec<bool> {
    let height = height as i32;
    let width = width as i32;
    let mut mask = vec![false; (height.max(0) as usize) * (width.max(0) as usize)];

    let nvert = vertices.len();
    if nvert == 0 || height <= 0 || width <= 0 {
        return mask;
    }

    // Vertices in f32, matching silx Polygon's float32 storage.
    let verts: Vec<(f32, f32)> = vertices
        .iter()
        .map(|&(r, c)| (r as f32, c as f32))
        .collect();

    let mut row_f_min = verts[0].0;
    let mut row_f_max = verts[0].0;
    for &(r, _) in &verts {
        if r < row_f_min {
            row_f_min = r;
        }
        if r > row_f_max {
            row_f_max = r;
        }
    }
    // silx: row_min = max(int(min(rows)), 0); row_max = min(int(max(rows)) + 1, height)
    let row_min = (row_f_min as i32).max(0);
    let row_max = ((row_f_max as i32) + 1).min(height);

    for row in row_min..row_max {
        let row_f = row as f32;
        // Start from the last vertex so all segments (including the closing
        // one) are visited.
        let (mut pt1y, mut pt1x) = verts[nvert - 1];
        let mut col_min = width - 1;
        let mut col_max = 0;
        let mut is_inside: i32 = 0;

        for &(pt2y, pt2x) in &verts {
            if (pt1y <= row_f && row_f < pt2y) || (pt2y <= row_f && row_f < pt1y) {
                // Intersection cast to int so that ]x, x+1] => x.
                let xinters =
                    (pt1x + (row_f - pt1y) * (pt2x - pt1x) / (pt2y - pt1y)).ceil() as i32 - 1;

                if xinters < col_min {
                    col_min = xinters;
                }
                if xinters > col_max {
                    col_max = xinters;
                }

                if xinters < 0 {
                    // Intersection left of the image seeds the xor scan.
                    is_inside ^= 1;
                } else if xinters < width {
                    let idx = (row as usize) * (width as usize) + (xinters as usize);
                    mask[idx] = !mask[idx];
                }
                // else: intersection on the right is ignored.
            }
            pt1y = pt2y;
            pt1x = pt2x;
        }

        if col_min < col_max {
            let col_min = col_min.max(0);
            let col_max = col_max.min(width - 1);

            // xor exclusive scan to fill the interior between intersections.
            for col in col_min..=col_max {
                let idx = (row as usize) * (width as usize) + (col as usize);
                let current = mask[idx] as i32;
                mask[idx] = is_inside != 0;
                is_inside ^= current;
            }
        }
    }

    mask
}

/// Generate the `(rows, cols)` image coordinates lying inside a disk.
///
/// Faithful port of `silx.image.shapes.circle_fill` (image/shapes.pyx): a
/// point at offset `(dr, dc)` from the center is inside when
/// `dr^2 + dc^2 < radius^2` (strict), scanned over
/// `-floor(|radius|) ..= ceil(|radius|)`. Coordinates may be negative.
pub fn circle_fill(crow: i64, ccol: i64, radius: f32) -> (Vec<i64>, Vec<i64>) {
    let radius = radius.abs();
    let i_radius = radius as i64;
    let r2 = radius * radius;

    // offsets: -i_radius ..= ceil(radius)
    let lo = -i_radius;
    let hi = radius.ceil() as i64;

    let mut rows = Vec::new();
    let mut cols = Vec::new();
    // silx iterates the squared offset grid in (row, col) order.
    for dr in lo..=hi {
        for dc in lo..=hi {
            let dr_f = dr as f32;
            let dc_f = dc as f32;
            if dr_f * dr_f + dc_f * dc_f < r2 {
                rows.push(crow + dr);
                cols.push(ccol + dc);
            }
        }
    }
    (rows, cols)
}

/// Generate the `(rows, cols)` image coordinates lying inside an ellipse.
///
/// Faithful port of `silx.image.shapes.ellipse_fill` (image/shapes.pyx): a
/// point at offset `(dr, dc)` is inside when
/// `dr^2 / radius_r^2 + dc^2 / radius_c^2 < 1` (strict). The row axis uses
/// `radius_r`, the column axis `radius_c`. Coordinates may be negative.
pub fn ellipse_fill(crow: i64, ccol: i64, radius_r: f32, radius_c: f32) -> (Vec<i64>, Vec<i64>) {
    let i_radius_r = radius_r.abs() as i64;
    let i_radius_c = radius_c.abs() as i64;
    let rr2 = radius_r * radius_r;
    let rc2 = radius_c * radius_c;

    let r_lo = -i_radius_r;
    let r_hi = radius_r.ceil() as i64;
    let c_lo = -i_radius_c;
    let c_hi = radius_c.ceil() as i64;

    let mut rows = Vec::new();
    let mut cols = Vec::new();
    for dr in r_lo..=r_hi {
        for dc in c_lo..=c_hi {
            let dr_f = dr as f32;
            let dc_f = dc as f32;
            if dr_f * dr_f / rr2 + dc_f * dc_f / rc2 < 1.0 {
                rows.push(crow + dr);
                cols.push(ccol + dc);
            }
        }
    }
    (rows, cols)
}

/// Generate the `(rows, cols)` image coordinates of a line between two end
/// points, both inclusive, thickened to `width` pixels.
///
/// Faithful port of `silx.image.shapes.draw_line` (image/shapes.pyx:195): a
/// Bresenham line where width is handled by drawing `width` parallel pixels
/// along the minor axis, offset back by `(width - 1) / 2`. The degenerate
/// case (`from == to`) returns the single end point regardless of width,
/// matching silx. Coordinates may be negative.
pub fn line_coords(row0: i64, col0: i64, row1: i64, col1: i64, width: i64) -> (Vec<i64>, Vec<i64>) {
    let dcol = (col1 - col0).abs();
    let drow = (row1 - row0).abs();
    let invert_coords = dcol < drow;

    // silx: single point when both deltas are zero (width ignored).
    if dcol == 0 && drow == 0 {
        return (vec![row0], vec![col0]);
    }

    let width = width.max(1);

    // Set the major axis `a` and minor axis `b` per the segment's octant.
    // `a` is the driving axis, `b` is thickened by `width`.
    let (da, db, step_a, step_b, a0, b0);
    if !invert_coords {
        da = dcol;
        db = drow;
        step_a = if col1 > col0 { 1 } else { -1 };
        step_b = if row1 > row0 { 1 } else { -1 };
        a0 = col0;
        b0 = row0;
    } else {
        da = drow;
        db = dcol;
        step_a = if row1 > row0 { 1 } else { -1 };
        step_b = if col1 > col0 { 1 } else { -1 };
        a0 = row0;
        b0 = col0;
    }

    let count = (da + 1) as usize;
    let wsize = width as usize;
    // Row-major (index, offset) buffers, matching silx's (da+1, width) arrays.
    let mut a_coords = Vec::with_capacity(count * wsize);
    let mut b_coords = Vec::with_capacity(count * wsize);

    let mut a = a0;
    let mut b = b0 - (width - 1) / 2;
    let mut delta = 2 * db - da;
    for _ in 0..count {
        for offset in 0..width {
            b_coords.push(b + offset);
            a_coords.push(a);
        }
        if delta >= 0 {
            b += step_b;
            delta -= 2 * da;
        }
        a += step_a;
        delta += 2 * db;
    }

    if !invert_coords {
        // a is the column axis, b is the row axis.
        (b_coords, a_coords)
    } else {
        // a is the row axis, b is the column axis.
        (a_coords, b_coords)
    }
}

/// The pencil samples a frame's raw pointer events amount to, in order, as
/// `(pixel, finished)`: a primary press inside `area` starts a stroke and paints
/// at once, every move while it lasts paints, and the release paints the last
/// sample and finishes (silx `DrawFreeHand`, no drag threshold). Samples are
/// clamped to `area`, as silx `PlotWidget.onMouseMove` does for a held button.
/// `active` is whether a stroke is already running and is updated; `on_layer`
/// tells whether the press landed on this plot rather than something over it.
pub(crate) fn pencil_steps(
    events: &[egui::Event],
    active: &mut bool,
    area: egui::Rect,
    on_layer: impl Fn(egui::Pos2) -> bool,
) -> Vec<(egui::Pos2, bool)> {
    let mut steps = Vec::new();
    for event in events {
        match *event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } if !*active && area.contains(pos) && on_layer(pos) => {
                *active = true;
                steps.push((pos, false));
            }
            egui::Event::PointerMoved(pos) if *active => steps.push((area.clamp(pos), false)),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                ..
            } if *active => {
                *active = false;
                steps.push((area.clamp(pos), true));
            }
            _ => {}
        }
    }
    steps
}

/// Where the brush preview is drawn for the pointer at `pointer`: during a
/// stroke the pointer clamped to `area` (silx `Select.onMove`), otherwise the
/// pointer itself and only inside `area` (silx `Idle.onLeave` cancels the
/// preview once the pointer leaves).
pub(crate) fn pencil_preview_cursor(
    pointer: Option<egui::Pos2>,
    area: egui::Rect,
    stroke_active: bool,
) -> Option<egui::Pos2> {
    let pointer = pointer?;
    if stroke_active {
        Some(area.clamp(pointer))
    } else {
        area.contains(pointer).then_some(pointer)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    fn toolbar_shows(tool: MaskTool, label: &str) -> bool {
        use egui_kittest::kittest::Queryable;
        let mut w = MaskToolsWidget::new(4, 4);
        w.active_tool = tool;
        let w = std::rc::Rc::new(std::cell::RefCell::new(w));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 300.0))
            .build_ui(move |ui| w.borrow_mut().show_toolbar(ui));
        h.run();
        h.query_all_by_label(label).next().is_some()
    }

    /// silx's undo / redo icons are `getIcon("edit-undo", SP_ArrowBack)` and
    /// `SP_ArrowForward`: with no theme icon, Fusion's plain filled triangle,
    /// no bar, in its 13 gray. At 16 px each pixel's alpha is within 48 levels
    /// of Qt's pixmap (`SP_ArrowBack` alpha below, columns 3..13 of rows
    /// 1..15; `SP_ArrowForward` is its mirror within 5 levels): tiny-skia's
    /// coverage comes in quarter pixels, and Qt's corner pixels, 105 beside
    /// its edge's 85, fall between them.
    #[test]
    fn undo_and_redo_are_qts_standard_arrows() {
        const BACK: [[u8; 10]; 14] = [
            [0, 0, 0, 0, 0, 0, 20, 201, 55, 0],
            [0, 0, 0, 0, 0, 20, 238, 255, 105, 0],
            [0, 0, 0, 0, 20, 237, 255, 255, 85, 0],
            [0, 0, 0, 20, 237, 255, 255, 255, 85, 0],
            [0, 0, 20, 237, 255, 255, 255, 255, 85, 0],
            [0, 20, 237, 255, 255, 255, 255, 255, 85, 0],
            [0, 234, 255, 255, 255, 255, 255, 255, 85, 0],
            [0, 234, 255, 255, 255, 255, 255, 255, 85, 0],
            [0, 18, 237, 255, 255, 255, 255, 255, 85, 0],
            [0, 0, 18, 237, 255, 255, 255, 255, 85, 0],
            [0, 0, 0, 18, 237, 255, 255, 255, 85, 0],
            [0, 0, 0, 0, 18, 237, 255, 255, 85, 0],
            [0, 0, 0, 0, 0, 19, 237, 255, 106, 0],
            [0, 0, 0, 0, 0, 0, 20, 201, 55, 0],
        ];
        let qt_back = |x: usize, y: usize| match (x.checked_sub(3), y.checked_sub(1)) {
            (Some(col), Some(row)) if col < 10 && row < 14 => BACK[row][col],
            _ => 0,
        };
        for (name, mirrored) in [("mask-undo", false), ("mask-redo", true)] {
            let svg = crate::widget::icons::svg_source(name).expect(name);
            let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default())
                .expect("valid svg");
            let mut pixmap = resvg::tiny_skia::Pixmap::new(16, 16).expect("pixmap");
            let scale = 16.0 / tree.size().width();
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            for (i, p) in pixmap.pixels().iter().enumerate() {
                let (x, y) = (i % 16, i / 16);
                let want = qt_back(if mirrored { 15 - x } else { x }, y);
                assert!(
                    p.alpha().abs_diff(want) <= 48,
                    "{name} ({x}, {y}): alpha {} against Qt's {want}",
                    p.alpha()
                );
                if p.alpha() == 255 {
                    let c = p.demultiply();
                    assert_eq!((c.red(), c.green(), c.blue()), (13, 13, 13), "{name}");
                }
            }
        }
    }

    /// silx `_updateInteractiveMode`: the Mask/Unmask radios show only while a
    /// drawing tool is active.
    #[test]
    fn mask_state_radios_follow_the_drawing_tool() {
        assert!(!toolbar_shows(MaskTool::None, "Unmask"));
        assert!(toolbar_shows(MaskTool::Rectangle, "Unmask"));
        assert!(toolbar_shows(MaskTool::Pencil, "Unmask"));
    }

    /// silx `pencilSetting.setVisible(self._drawingMode == "pencil")`.
    #[test]
    fn pencil_width_shows_only_for_the_pencil() {
        assert!(!toolbar_shows(MaskTool::None, "Pencil size:"));
        assert!(!toolbar_shows(MaskTool::Rectangle, "Pencil size:"));
        assert!(toolbar_shows(MaskTool::Pencil, "Pencil size:"));
    }

    /// silx `_initDrawGroupBox`: browse, rectangle, ellipse, polygon, pencil,
    /// each with its silx tooltip.
    #[test]
    fn draw_tools_follow_the_silx_order_and_tooltips() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 200.0))
            .build_ui(move |ui| w.borrow_mut().show_toolbar(ui));
        h.run();
        let tips = [
            "Rectangle selection tool: (Un)Mask a rectangular region R",
            "Elipse selection tool: (Un)Mask a elipse region R",
            "Polygon selection tool: (Un)Mask a polygonal region S\n\
             Left-click to place new polygon corners\n\
             Left-click on first corner to close the polygon",
            "Pencil tool: (Un)Mask using a pencil P",
        ];
        let xs: Vec<f32> = tips
            .iter()
            .map(|t| h.get_by_label(t).rect().left())
            .collect();
        assert!(xs.windows(2).all(|p| p[0] < p[1]), "tool order: {xs:?}");
    }

    /// silx `undoAction` / `redoAction` tooltips.
    #[test]
    fn undo_and_redo_have_the_silx_tooltips() {
        use egui_kittest::kittest::Queryable;
        for tip in [
            "Undo last mask change Ctrl+Z",
            "Redo last undone mask change Ctrl+Y",
        ] {
            let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(900.0, 300.0))
                .build_ui(move |ui| w.borrow_mut().show_toolbar(ui));
            h.run();
            assert!(h.query_by_label(tip).is_some(), "{tip}");
        }
    }

    /// silx `_saveMask` / `_loadMask` dialog filters.
    #[test]
    fn dialog_filters_follow_silx() {
        let names = |f: Vec<MaskFilter>| f.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(
            names(mask_save_filters()),
            ["EDF", "TIFF", "NumPy binary file", "HDF5", "Fit2D mask"]
        );
        let load = mask_load_filters();
        assert_eq!(
            names(load.clone()),
            [
                "All supported files",
                "EDF files",
                "TIFF files",
                "NumPy binary files",
                "HDF5 files",
                "Fit2D mask files",
                "All files",
            ]
        );
        assert_eq!(
            load[0].1,
            [
                "edf", "tif", "tiff", "npy", "h5", "nx5", "nxs", "hdf", "hdf5", "cxi", "msk"
            ]
        );
    }

    /// `<small>` is 0.8 of the base font's point size, rounded to whole points,
    /// whatever the host's Body size is.
    #[test]
    fn transparency_captions_are_the_body_size_times_point_eight() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 300.0))
            .build_ui(move |ui| {
                ui.style_mut()
                    .text_styles
                    .get_mut(&egui::TextStyle::Body)
                    .unwrap()
                    .size = 20.0;
                w.borrow_mut().show_toolbar(ui)
            });
        h.run();
        let font = crate::widget::plot_font::bold_font_id(&h.ctx, 16.0);
        let expected = h.ctx.fonts_mut(|f| {
            f.layout_no_wrap("Transparent".into(), font, egui::Color32::WHITE)
                .size()
                .x
        });
        let width = h.get_by_label("Transparent").rect().width();
        assert!((width - expected).abs() < 0.6, "{width} vs {expected}");
    }

    #[test]
    fn level_tooltip_and_transparency_captions_are_silx() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 300.0))
            .build_ui(move |ui| w.borrow_mut().show_toolbar(ui));
        h.run();
        assert!(h.query_by_label("Transparent").is_some());
        assert!(h.query_by_label("Opaque").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Mask level:")
            .hover();
        h.run();
        assert!(
            h.query_by_label(
                "Choose which mask level is edited.\nA mask can have up to 255 non-overlapping levels."
            )
            .is_some()
        );
    }

    /// silx `_initMaskGroupBox`: Load, Save, Undo, Redo, Invert, Clear,
    /// Clear all; Load and Save are icon buttons.
    #[test]
    fn mask_actions_follow_the_silx_order() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 200.0))
            .build_ui(move |ui| w.borrow_mut().show_toolbar(ui));
        h.run();
        assert!(h.query_by_label("Save...").is_none(), "Save is icon-only");
        let xs: Vec<f32> = [
            "Load mask from file",
            "Save mask to file",
            "Undo last mask change Ctrl+Z",
            "Redo last undone mask change Ctrl+Y",
            "Invert current mask (Ctrl+I)",
            "Clear current mask level (Del)",
            "Clear all mask levels",
        ]
        .iter()
        .map(|t| h.get_by_label(t).rect().left())
        .collect();
        assert!(xs.windows(2).all(|p| p[0] < p[1]), "action order: {xs:?}");
    }

    #[test]
    fn invert_clear_and_load_are_icon_buttons_with_the_silx_tooltips() {
        // silx `_BaseMaskToolsWidget`: `QToolButton`s whose default action has an
        // icon show the icon only; the text lives in the tooltip.
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 4)));
        let wc = w.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 200.0))
            .build_ui(move |ui| wc.borrow_mut().show_toolbar(ui));
        h.run();
        for text in ["Invert", "Clear", "Clear all", "Load..."] {
            assert!(h.query_by_label(text).is_none(), "{text} is icon-only");
        }
        h.get_by_label("Clear all mask levels");
        h.get_by_label("Clear current mask level (Del)");
        h.get_by_label("Load mask from file");
        h.get_by_label("Invert current mask (Ctrl+I)").click();
        h.run();
        assert!(w.borrow().selection_mask().iter().all(|&v| v != 0));
    }

    #[test]
    fn draws_land_in_cells_through_the_image_origin_and_scale() {
        // silx `_plotDrawEvent`: `(points - origin) / scale`, `size / scale`.
        let mut w = MaskToolsWidget::new(8, 8);
        w.set_placement((10.0, 20.0), (2.0, 4.0));
        w.fill_from_draw(
            &DrawParams::Rectangle {
                x: 12.0,
                y: 28.0,
                width: 4.0,
                height: 8.0,
            },
            true,
        );
        let cells: Vec<(usize, usize)> = (0..64)
            .filter(|&k| w.mask[k] != 0)
            .map(|k| (k / 8, k % 8))
            .collect();
        // row = int((28-20)/4) = 2, col = int((12-10)/2) = 1, 2x2 extent, inclusive.
        let want: Vec<(usize, usize)> =
            (2..=4).flat_map(|r| (1..=3).map(move |c| (r, c))).collect();
        assert_eq!(cells, want);
        assert_eq!(w.placement(), ((10.0, 20.0), (2.0, 4.0)));
    }

    #[test]
    fn rectangle_draw_with_negative_scale_extends_toward_lower_cells() {
        // silx `_plotDrawEvent` rectangle: height = int(|2 / -2|) = 1,
        // width = int(|4 / -2|) = 2, row = int((6 - 10) / -2) - height = 1,
        // col = int((4 - 10) / -2) - width = 1; masks rows 1..=2, cols 1..=3.
        let mut w = MaskToolsWidget::new(8, 8);
        w.set_placement((10.0, 10.0), (-2.0, -2.0));
        w.fill_from_draw(
            &DrawParams::Rectangle {
                x: 4.0,
                y: 6.0,
                width: 4.0,
                height: 2.0,
            },
            true,
        );
        let cells: Vec<(usize, usize)> = (0..64)
            .filter(|&k| w.mask[k] != 0)
            .map(|k| (k / 8, k % 8))
            .collect();
        let want: Vec<(usize, usize)> =
            (1..=2).flat_map(|r| (1..=3).map(move |c| (r, c))).collect();
        assert_eq!(cells, want);
    }

    #[test]
    fn single_key_shortcuts_select_tools_and_clear() {
        let mut w = MaskToolsWidget::new(4, 4);
        w.mask[5] = 1;
        let ctx = egui::Context::default();
        let press = |w: &mut MaskToolsWidget, key| {
            let ev = egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            let input = egui::RawInput {
                events: vec![ev],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| w.show_toolbar(ui))
                .textures_delta
                .clear();
        };
        press(&mut w, egui::Key::P);
        assert_eq!(w.active_tool, MaskTool::Pencil);
        press(&mut w, egui::Key::S);
        assert_eq!(w.active_tool, MaskTool::Polygon);
        press(&mut w, egui::Key::Delete);
        assert!(w.mask.iter().all(|&m| m == 0));
    }

    /// silx `undoAction` / `redoAction` carry `QKeySequence.Undo` / `.Redo`
    /// (`_BaseMaskToolsWidget.py:613-633`): Ctrl+Z, and Ctrl+Y or Ctrl+Shift+Z,
    /// each firing only while its action is enabled; a focused line edit
    /// takes them for its own history instead.
    #[test]
    fn undo_and_redo_keys_step_the_mask_history() {
        use egui::{Key, Modifiers};
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        w.borrow_mut().mask[0] = 1;
        w.borrow_mut().commit();
        let shown = w.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 300.0))
            .build_ui(move |ui| shown.borrow_mut().show_toolbar(ui));
        h.run();
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let mut press = |modifiers, key| {
            h.key_press_modifiers(modifiers, key);
            h.run();
            w.borrow().mask[0]
        };
        assert_eq!(press(ctrl, Key::Z), 0);
        assert_eq!(press(ctrl, Key::Z), 0, "nothing left to undo");
        assert_eq!(press(ctrl, Key::Y), 1);
        assert_eq!(press(ctrl, Key::Z), 0);
        assert_eq!(press(ctrl | Modifiers::SHIFT, Key::Z), 1);
        assert_eq!(
            press(ctrl | Modifiers::SHIFT, Key::Z),
            1,
            "Redo is disabled and Ctrl+Shift+Z is not Undo's Ctrl+Z"
        );
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Mask level:")
            .click();
        h.run();
        assert!(h.ctx.memory(|m| m.focused().is_some()));
        h.key_press_modifiers(ctrl, Key::Z);
        h.run();
        assert_eq!(w.borrow().mask[0], 1, "the focused field keeps Ctrl+Z");
    }

    fn temp_mask_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("rsplot_mask_box_{}_{name}", std::process::id()))
    }

    fn toolbar_harness(
        w: &std::rc::Rc<std::cell::RefCell<MaskToolsWidget>>,
    ) -> egui_kittest::Harness<'static> {
        let shown = w.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 400.0))
            .build_ui(move |ui| shown.borrow_mut().show_toolbar(ui));
        h.run();
        h
    }

    /// silx `_loadMask` (MaskToolsWidget.py:667-674): a load cropped or padded
    /// to the image raises the Warning box with `load`'s `RuntimeWarning`
    /// text, as silx shows it for a (2, 2) mask on a (3, 4) image; OK closes it.
    #[test]
    fn a_resized_load_raises_the_warning_box() {
        use egui_kittest::kittest::Queryable;
        let path = temp_mask_path("small.npy");
        MaskToolsWidget::new(2, 2).save_npy(&path).unwrap();
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(4, 3)));
        w.borrow_mut().load_mask_file(path.clone());
        let _ = std::fs::remove_file(&path);
        let mut h = toolbar_harness(&w);
        let text =
            "Mask loaded but an operation was applied.\nMask was resized from (2, 2) to (3, 4)";
        h.get_by_label(text);
        h.get_by_label("OK").click();
        h.run();
        assert!(h.query_by_label(text).is_none());
        assert!(w.borrow().message.is_none());
    }

    /// silx `_loadMask`'s Critical box (MaskToolsWidget.py:675-680) for an
    /// unsupported extension (`load`, 621-623) and for a cancelled HDF5
    /// dataset choice (618-620); Escape presses its one button.
    #[test]
    fn a_failed_load_raises_the_critical_box() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        w.borrow_mut().load_mask_file(temp_mask_path("mask.TXT"));
        let mut h = toolbar_harness(&w);
        h.get_by_label("Cannot load mask from file. Extension 'txt' is not supported.");
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(w.borrow().message.is_none());

        let path = h5_temp_path("cancelled");
        MaskToolsWidget::new(2, 2).save_h5(&path).unwrap();
        w.borrow_mut().begin_h5_load(path.clone().into()).unwrap();
        h.run();
        h.get_by_label("Cancel").click();
        h.run();
        let _ = std::fs::remove_file(&path);
        h.get_by_label("Cannot load mask from file. Could not load mask from HDF5 dataset");
    }

    /// silx `_saveMask`'s Critical box (MaskToolsWidget.py:778-790), titled
    /// "Saving mask file", with the texts silx shows for an unwritable
    /// directory: `OSError.strerror` for EDF, `save`'s own error for npy
    /// (122-126). The window's close button dismisses it.
    #[test]
    fn a_failed_save_raises_the_critical_box() {
        use egui_kittest::kittest::Queryable;
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        let dir = std::path::Path::new("/nonexistent_dir_rsplot");
        let edf = dir.join("x.edf");
        let err = std::fs::File::create(&edf).unwrap_err();
        w.borrow_mut().save_mask_file(edf.clone());
        let mut h = toolbar_harness(&w);
        h.get_by_label("Saving mask file");
        h.get_by_label(&format!(
            "Cannot save file {}\n{}",
            edf.display(),
            strerror(&err)
        ));
        h.get_by_label("Close window").click();
        h.run();
        assert!(w.borrow().message.is_none());

        let npy = dir.join("x.npy");
        w.borrow_mut().save_mask_file(npy.clone());
        h.run();
        h.get_by_label(&format!(
            "Cannot save file {}\nMask file can't be written",
            npy.display()
        ));
    }

    /// silx `_saveMask` removes an existing file before saving
    /// (MaskToolsWidget.py:759-773): a hard link to another file is replaced,
    /// not written through; a directory in the way raises "Removing existing
    /// file" and leaves `maskFileDir`; HDF5 keeps the file it appends to.
    #[test]
    fn save_replaces_an_existing_file_except_hdf5() {
        use egui_kittest::kittest::Queryable;
        let other = temp_mask_path("other.bin");
        let path = temp_mask_path("linked.edf");
        std::fs::write(&other, b"old").unwrap();
        std::fs::hard_link(&other, &path).unwrap();
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        w.borrow_mut().save_mask_file(path.clone());
        let (kept, written) = (std::fs::read(&other), std::fs::read(&path));
        let _ = (std::fs::remove_file(&other), std::fs::remove_file(&path));
        assert!(w.borrow().message.is_none());
        assert_eq!(kept.unwrap(), b"old");
        assert!(written.unwrap().starts_with(b"{"), "an EDF header");

        let dir = temp_mask_path("dir.edf");
        std::fs::create_dir_all(&dir).unwrap();
        let err = std::fs::remove_file(&dir).unwrap_err();
        w.borrow_mut()
            .set_mask_file_directory(Some("/elsewhere".into()));
        w.borrow_mut().save_mask_file(dir.clone());
        let _ = std::fs::remove_dir(&dir);
        assert_eq!(w.borrow().mask_file_dir, Some("/elsewhere".into()));
        let mut h = toolbar_harness(&w);
        h.get_by_label("Removing existing file");
        h.get_by_label(&format!(
            "Cannot save.\nInput Output Error: {}",
            strerror(&err)
        ));
        h.get_by_label("OK").click();
        h.run();
        assert!(w.borrow().message.is_none());

        let h5 = h5_temp_path("appended");
        MaskToolsWidget::new(2, 2).save_h5(&h5).unwrap();
        w.borrow_mut().save_mask_file(h5.clone().into());
        let exists = std::path::Path::new(&h5).exists();
        let _ = std::fs::remove_file(&h5);
        assert!(exists);
        assert!(w.borrow().message.is_none());
    }

    /// The mask shortcuts whose press changed the widget: Ctrl+I, Ctrl+Z, P,
    /// S and Delete, each of which acts on a 2x2 mask `[1, 0, 0, 0]` with
    /// one change to undo and no tool.
    fn shortcuts_through(
        h: &mut egui_kittest::Harness<'_>,
        w: &std::rc::Rc<std::cell::RefCell<MaskToolsWidget>>,
    ) -> Vec<&'static str> {
        use egui::{Key, Modifiers};
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let keys = [
            ("Ctrl+I", ctrl, Key::I),
            ("Ctrl+Z", ctrl, Key::Z),
            ("P", Modifiers::NONE, Key::P),
            ("S", Modifiers::NONE, Key::S),
            ("Delete", Modifiers::NONE, Key::Delete),
        ];
        let state = |w: &MaskToolsWidget| (w.mask.clone(), w.active_tool);
        keys.into_iter()
            .filter(|&(_, modifiers, key)| {
                let before = state(&w.borrow());
                h.key_press_modifiers(modifiers, key);
                h.run();
                state(&w.borrow()) != before
            })
            .map(|(name, ..)| name)
            .collect()
    }

    fn masked_corner() -> std::rc::Rc<std::cell::RefCell<MaskToolsWidget>> {
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        w.borrow_mut().mask[0] = 1;
        w.borrow_mut().commit();
        w
    }

    /// silx's mask shortcuts are actions of the plot window, which a modal
    /// `QMessageBox.exec()` (MaskToolsWidget.py:667-682) keeps from every
    /// key until it closes.
    #[test]
    fn the_message_box_stops_the_mask_shortcuts() {
        use egui_kittest::kittest::Queryable;
        let w = masked_corner();
        w.borrow_mut().message = Some(MaskMessage::load_failed("x"));
        let mut h = toolbar_harness(&w);
        assert_eq!(shortcuts_through(&mut h, &w), Vec::<&str>::new());
        h.get_by_label("OK").click();
        h.run();
        h.run();
        assert_eq!(
            shortcuts_through(&mut h, &w),
            ["Ctrl+I", "Ctrl+Z", "P", "S", "Delete"]
        );
    }

    /// silx `_selectDataset`'s `DatasetDialog.exec()` (MaskToolsWidget.py:76)
    /// is modal too.
    #[test]
    fn the_dataset_dialog_stops_the_mask_shortcuts() {
        use egui_kittest::kittest::Queryable;
        let w = masked_corner();
        let path = h5_temp_path("modal");
        MaskToolsWidget::new(2, 2).save_h5(&path).unwrap();
        w.borrow_mut().begin_h5_load(path.clone().into()).unwrap();
        let mut h = toolbar_harness(&w);
        let _ = std::fs::remove_file(&path);
        h.get_by_label("Select a 2D dataset");
        assert_eq!(shortcuts_through(&mut h, &w), Vec::<&str>::new());
    }

    /// `DatasetDialog.exec()` (MaskToolsWidget.py:76) is a `QDialog`, which
    /// Escape rejects: a load then fails (618-620) and a save stops quietly.
    #[test]
    fn escape_rejects_the_dataset_dialog() {
        let w = masked_corner();
        let path = h5_temp_path("escape");
        MaskToolsWidget::new(2, 2).save_h5(&path).unwrap();
        let mut h = toolbar_harness(&w);
        for load in [true, false] {
            if load {
                w.borrow_mut().begin_h5_load(path.clone().into()).unwrap();
            } else {
                w.borrow_mut().begin_h5_save(path.clone().into()).unwrap();
            }
            h.run();
            h.key_press(egui::Key::Escape);
            h.run();
            assert!(w.borrow().pending_h5.is_none(), "load {load}");
            assert_eq!(w.borrow_mut().message.take().is_some(), load);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn toolbar_tool_buttons_paint_silx_icon_textures() {
        // silx `drawActionGroup`: browse (pan), rectangle, ellipse, polygon
        // and pencil are icon-only tool buttons, plus load, save, invert, clear
        // clear all, undo and redo; there is no eraser action.
        let mut w = MaskToolsWidget::new(4, 4);
        let n = crate::widget::icons::textured_meshes(|ui| w.show_toolbar(ui));
        assert_eq!(n, 12);
    }

    use super::*;

    /// silx re-reads `_isMasking()` on every pencil event
    /// (`MaskToolsWidget.py:855`), so pressing or releasing Ctrl mid-stroke
    /// flips the direction from that event on.
    #[test]
    fn ctrl_toggled_mid_stroke_flips_the_pencil_direction() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::PlotView;
        let ctx = egui::Context::default();
        let mut plot = crate::core::plot::Plot::new(0);
        plot.limits = (0.0, 20.0, 0.0, 20.0);
        let mut w = MaskToolsWidget::new(20, 20);
        w.active_tool = MaskTool::Pencil;
        w.mask_state = true;
        let screen = egui::vec2(300.0, 300.0);
        let mut frame = |w: &mut MaskToolsWidget, mut events: Vec<egui::Event>, ctrl: bool| {
            events.insert(
                0,
                egui::Event::ModifiersChanged(if ctrl {
                    egui::Modifiers::COMMAND
                } else {
                    egui::Modifiers::NONE
                }),
            );
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut area = egui::Rect::NOTHING;
            let _ = ctx.run_headless(raw, |ui| {
                let resp = PlotView::new().show(ui, &mut plot);
                area = resp.transform.area;
                w.handle_interaction(&resp);
            });
            area
        };
        let area = frame(&mut w, vec![], false);
        let a = area.center() - egui::vec2(60.0, 60.0);
        let b = area.center() + egui::vec2(60.0, 60.0);
        let c = area.center() + egui::vec2(60.0, -60.0);
        let masked = |w: &MaskToolsWidget| w.mask.iter().filter(|&&v| v != 0).count();

        frame(
            &mut w,
            vec![
                egui::Event::PointerMoved(a),
                egui::Event::PointerButton {
                    pos: a,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            false,
        );
        assert!(masked(&w) > 0, "the press masks");
        // Ctrl goes down mid-stroke: the segment a -> b unmasks.
        frame(&mut w, vec![egui::Event::PointerMoved(b)], true);
        assert_eq!(masked(&w), 0, "Ctrl mid-stroke unmasks");
        // Ctrl released: the next segment masks again.
        frame(&mut w, vec![egui::Event::PointerMoved(c)], false);
        assert!(masked(&w) > 0, "releasing Ctrl masks again");
    }

    /// The stroke colours of every shape in `shapes`, nested ones included.
    pub(crate) fn stroke_colours(shapes: &[egui::epaint::ClippedShape]) -> Vec<Color32> {
        fn walk(shape: &egui::Shape, out: &mut Vec<Color32>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::LineSegment { stroke, .. } => out.push(stroke.color),
                egui::Shape::Path(p) => {
                    if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                        out.push(c);
                    }
                }
                egui::Shape::Rect(r) => out.push(r.stroke.color),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// silx draws the pencil and the shape being drawn in
    /// `getCurrentMaskColor()` (_BaseMaskToolsWidget.py:1126-1162): the
    /// selected level's own colour, else the default overlay colour.
    #[test]
    fn the_draw_preview_takes_the_selected_levels_colour() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let base = Color32::from_rgb(200, 30, 180);
        let own = Color32::from_rgb(12, 200, 34);
        for tool in [MaskTool::Pencil, MaskTool::Rectangle] {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = MaskToolsWidget::new(20, 20);
            w.active_tool = tool;
            w.color = base;
            w.set_mask_colors([12, 200, 34], Some(2));
            let mut frame = |w: &mut MaskToolsWidget, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp);
                });
                (area, stroke_colours(&out.shapes))
            };
            let (area, _) = frame(&mut w, vec![]);
            let a = area.center() - egui::vec2(40.0, 40.0);
            let b = area.center() + egui::vec2(40.0, 40.0);
            for (level, colour) in [(2, own), (1, base)] {
                // A level change re-arms the draw, so each level starts its own.
                w.level = level;
                frame(&mut w, vec![egui::Event::PointerMoved(a), button(a, true)]);
                let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(b)]);
                assert!(colours.contains(&colour), "{tool:?} at level {level}");
                let other = if colour == own { base } else { own };
                assert!(!colours.contains(&other), "{tool:?} at level {level}");
                frame(&mut w, vec![button(b, false)]);
            }
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// silx re-arms the draw mode on `_updateColors`, that is on a level,
    /// transparency or colour change (_BaseMaskToolsWidget.py:1054-1088), and
    /// re-arming cancels the polygon in progress (PlotInteraction.py:1863-1866).
    #[test]
    fn a_level_transparency_or_colour_change_drops_the_polygon_in_progress() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let base = Color32::from_rgb(200, 30, 180);
        let own = Color32::from_rgb(12, 200, 34);
        type Change = fn(&mut MaskToolsWidget);
        let changes: [(&str, Change); 4] = [
            ("none", |_| {}),
            ("level", |w| w.level = 2),
            ("transparency", |w| w.set_transparency(0.5)),
            ("colour", |w| w.set_mask_colors([12, 200, 34], Some(1))),
        ];
        for (name, change) in changes {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = MaskToolsWidget::new(20, 20);
            w.active_tool = MaskTool::Polygon;
            w.color = base;
            let mut frame = |w: &mut MaskToolsWidget, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp);
                });
                (area, stroke_colours(&out.shapes))
            };
            let (area, _) = frame(&mut w, vec![]);
            let at = |dx: f32, dy: f32| area.center() + egui::vec2(dx, dy);
            for p in [at(-40.0, -40.0), at(40.0, -40.0)] {
                frame(&mut w, vec![egui::Event::PointerMoved(p), button(p, true)]);
                frame(&mut w, vec![button(p, false)]);
            }
            let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(at(40.0, 40.0))]);
            assert!(colours.contains(&base), "{name}: the polygon is drawn");
            change(&mut w);
            let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(at(-40.0, 40.0))]);
            let drawn = colours.contains(&base) || colours.contains(&own);
            assert_eq!(drawn, name == "none", "{name}");
        }
    }

    /// silx commits the stroke on `drawingFinished`
    /// (`MaskToolsWidget.py:871-873`): one undo step per stroke.
    #[test]
    fn a_finished_pencil_stroke_is_one_undo_step() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::PlotView;
        let ctx = egui::Context::default();
        let mut plot = crate::core::plot::Plot::new(0);
        plot.limits = (0.0, 20.0, 0.0, 20.0);
        let mut w = MaskToolsWidget::new(20, 20);
        w.active_tool = MaskTool::Pencil;
        let screen = egui::vec2(300.0, 300.0);
        let mut frame = |w: &mut MaskToolsWidget, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut area = egui::Rect::NOTHING;
            let _ = ctx.run_headless(raw, |ui| {
                let resp = PlotView::new().show(ui, &mut plot);
                area = resp.transform.area;
                w.handle_interaction(&resp);
            });
            area
        };
        let area = frame(&mut w, vec![]);
        let a = area.center() - egui::vec2(60.0, 60.0);
        let b = area.center() + egui::vec2(60.0, 60.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut w, vec![egui::Event::PointerMoved(a), button(a, true)]);
        frame(&mut w, vec![egui::Event::PointerMoved(b)]);
        assert!(
            !w.can_undo(),
            "nothing is committed while the button is held"
        );
        frame(&mut w, vec![button(b, false)]);
        assert!(w.can_undo(), "the release commits the stroke");
        assert!(w.undo());
        assert!(
            w.mask.iter().all(|&v| v == 0),
            "one undo removes the stroke"
        );
    }

    #[test]
    fn pencil_cell_truncates_toward_zero_like_silx_int() {
        // R2-22: silx `int(col), int(row)` (MaskToolsWidget.py:858). A stroke
        // just outside the top/left edge anchors at the edge cell 0, not −1.
        assert_eq!(pencil_cell(2.7, 3.9), (3, 2));
        assert_eq!(pencil_cell(-0.5, -0.5), (0, 0));
        assert_eq!(pencil_cell(-1.5, 0.5), (0, -1));
        // Consistent with the port's own rectangle converter.
        assert_eq!(rect_params_to_cells(-0.5, -0.5, 1.0, 1.0).0, 0);
    }

    #[test]
    fn overlay_color_adapts_to_the_image_colormap() {
        use crate::core::colormap::{Colormap, ColormapName};

        // R2-10: silx `_setOverlayColorForImage` (MaskToolsWidget.py:449-458)
        // re-derives the base overlay color from the image's colormap on every
        // sync; the constructor gray is only a pre-first-image placeholder.
        let mut mask = MaskToolsWidget::new(4, 4);
        assert_eq!(mask.color, Color32::from_rgb(160, 160, 164), "placeholder");

        mask.set_overlay_color_for_colormap(&Colormap::new(ColormapName::Gray, 0.0, 1.0));
        assert_eq!(mask.color, Color32::from_rgb(255, 102, 255), "pink on gray");

        mask.set_overlay_color_for_colormap(&Colormap::new(ColormapName::Inferno, 0.0, 1.0));
        assert_eq!(mask.color, Color32::from_rgb(0, 255, 0), "green on inferno");

        // Per-level overrides survive the adaptation (silx only replaces
        // `_defaultOverlayColor`; `_overlayColors` overrides stay).
        mask.level = 1;
        mask.set_mask_colors([9, 8, 7], Some(1));
        mask.set_overlay_color_for_colormap(&Colormap::new(ColormapName::Blue, 0.0, 1.0));
        assert_eq!(mask.current_mask_color(), Color32::from_rgb(9, 8, 7));
        assert_eq!(mask.color, Color32::from_rgb(255, 255, 0), "yellow on blue");
    }

    /// silx `_saveMask`'s naming (MaskToolsWidget.py:740-757) under the
    /// filter the name implies: a name without one of the filters' own
    /// extensions gets the default EDF filter's ".edf", a name with one is
    /// kept in any case.
    #[test]
    fn save_name_follows_the_selected_filter() {
        let named = |name: &str| {
            let (path, kind) = save_name(name.into(), &mask_save_filters());
            (path.to_string_lossy().into_owned(), kind)
        };
        assert_eq!(named("/d/mask"), ("/d/mask.edf".into(), "edf"));
        assert_eq!(named("/d/M.EDF"), ("/d/M.EDF".into(), "edf"));
        assert_eq!(named("/d/m.tif"), ("/d/m.tif".into(), "tif"));
        // The TIFF filter lists "*.tif" only.
        assert_eq!(named("/d/M.TIFF"), ("/d/M.TIFF.edf".into(), "edf"));
        assert_eq!(named("/d/m.npy"), ("/d/m.npy".into(), "npy"));
        assert_eq!(named("/d/m.NXS"), ("/d/m.NXS".into(), "nxs"));
        assert_eq!(named("/d/m.hdf5"), ("/d/m.hdf5".into(), "hdf5"));
        assert_eq!(named("/d/M.MSK"), ("/d/M.MSK".into(), "msk"));
        assert_eq!(named("/d/m.txt"), ("/d/m.txt.edf".into(), "edf"));
        assert_eq!(named("/d/m.v1"), ("/d/m.v1.edf".into(), "edf"));
    }

    /// A name without a filter's extension saves an EDF file under the name
    /// with ".edf" appended, as silx's dialog does with its default filter
    /// (MaskToolsWidget.py:753-756).
    #[test]
    fn an_unsuffixed_save_writes_edf() {
        let chosen = temp_mask_path("unsuffixed.v1");
        let edf = temp_mask_path("unsuffixed.v1.edf");
        let mut w = MaskToolsWidget::new(2, 2);
        w.save_mask_file(chosen.clone());
        let written = std::fs::read(&edf);
        let _ = std::fs::remove_file(&edf);
        assert!(w.message.is_none());
        assert!(!chosen.exists());
        assert!(written.unwrap().starts_with(b"{"), "an EDF header");
        assert_eq!(w.drain_events().last(), Some(&MaskEvent::Saved(edf)),);
    }

    #[test]
    fn mask_load_format_requires_a_known_extension() {
        use std::path::Path;
        assert_eq!(
            resolve_mask_load_format(Path::new("m.npy")).unwrap(),
            MaskFileFormat::Npy
        );
        assert_eq!(
            resolve_mask_load_format(Path::new("m.edf")).unwrap(),
            MaskFileFormat::Edf
        );
        assert_eq!(
            resolve_mask_load_format(Path::new("m.Npy")).unwrap(),
            MaskFileFormat::Npy
        );
        // TIFF (.tif/.tiff) is now a supported load format.
        assert_eq!(
            resolve_mask_load_format(Path::new("m.tiff")).unwrap(),
            MaskFileFormat::Tiff
        );
        // HDF5 extensions resolve to the H5 format.
        assert_eq!(
            resolve_mask_load_format(Path::new("m.h5")).unwrap(),
            MaskFileFormat::H5
        );
        assert_eq!(
            resolve_mask_load_format(Path::new("m.HDF5")).unwrap(),
            MaskFileFormat::H5
        );
        // fit2d .msk now resolves too.
        assert_eq!(
            resolve_mask_load_format(Path::new("m.msk")).unwrap(),
            MaskFileFormat::Msk
        );
        // A file's format cannot be guessed: a missing or unknown extension
        // errors (faithful to silx `load` raising on an unknown extension).
        assert!(resolve_mask_load_format(Path::new("mask")).is_err());
        assert!(resolve_mask_load_format(Path::new("m.bogus")).is_err());
    }

    #[test]
    fn pencil_preview_polygon_lies_on_the_scaled_circle_around_center() {
        // silx updatePencilShape: 13 points at center + width/2 * |scale| *
        // (cos, sin), first vertex at angle 0 (PlotInteraction.py:988, 1002-1017).
        let c = (3.0, -2.0);
        let (rx, ry) = (2.5 * 2.0, 2.5 * 0.5);
        let pts = pencil_preview_polygon(c, 5.0, (2.0, -0.5));
        assert_eq!(pts.len(), 13);
        for (x, y) in &pts {
            let d = ((x - c.0) / rx).powi(2) + ((y - c.1) / ry).powi(2);
            assert!(
                (d - 1.0).abs() < 1e-9,
                "point ({x},{y}) off the ellipse: {d}"
            );
        }
        assert!((pts[0].0 - (c.0 + rx)).abs() < 1e-9, "first.x {}", pts[0].0);
        assert!((pts[0].1 - c.1).abs() < 1e-9, "first.y {}", pts[0].1);
    }

    /// The pixel size of the one pencil preview ring in `shapes`: the
    /// bounding box of its closed 14-point gap line, white under a dark
    /// pencil colour.
    pub(crate) fn pencil_ring_size(shapes: &[egui::epaint::ClippedShape]) -> egui::Vec2 {
        let rings: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Path(p)
                    if p.points.len() == 14
                        && p.points.first() == p.points.last()
                        && p.stroke.color == egui::epaint::ColorMode::Solid(Color32::WHITE) =>
                {
                    Some(egui::Rect::from_points(&p.points))
                }
                _ => None,
            })
            .collect();
        assert_eq!(rings.len(), 1, "one pencil preview ring");
        rings[0].size()
    }

    /// silx `updatePencilShape` scales the pencil circle by the active
    /// image's scale (PlotInteraction.py:1002-1017): `brush_size` image
    /// pixels wide on each axis, an ellipse in data space.
    #[test]
    fn the_pencil_preview_is_scaled_by_the_image_scale() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let ring = |scale: (f64, f64)| {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = MaskToolsWidget::new(20, 20);
            w.active_tool = MaskTool::Pencil;
            w.brush_size = 4;
            w.color = Color32::from_rgb(20, 20, 120);
            w.set_placement((0.0, 0.0), scale);
            let mut frame = |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp);
                });
                (area, out.shapes)
            };
            let (area, _) = frame(vec![]);
            let (_, shapes) = frame(vec![egui::Event::PointerMoved(area.center())]);
            pencil_ring_size(&shapes)
        };
        let plain = ring((1.0, 1.0));
        let scaled = ring((2.0, -0.5));
        assert!(
            (scaled.x / plain.x - 2.0).abs() < 1e-3,
            "{plain:?} -> {scaled:?}"
        );
        assert!(
            (scaled.y / plain.y - 0.5).abs() < 1e-3,
            "{plain:?} -> {scaled:?}"
        );
    }

    #[test]
    fn clear_only_affects_current_level() {
        // Mirrors silx BaseMask.clear(level): only `level` pixels go to 0.
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![1, 2, 1, 0];
        w.level = 1;
        w.clear();
        assert_eq!(w.mask, vec![0, 2, 0, 0]);
    }

    #[test]
    fn clear_all_resets_every_level() {
        // Mirrors silx resetSelectionMask: whole buffer back to 0.
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![1, 2, 255, 0];
        w.clear_all();
        assert_eq!(w.mask, vec![0, 0, 0, 0]);
    }

    #[test]
    fn undo_is_noop_with_only_baseline() {
        // silx undo requires len(history) > 1: a fresh widget cannot undo.
        let mut w = MaskToolsWidget::new(2, 2);
        assert!(!w.can_undo());
        assert!(!w.undo());
    }

    #[test]
    fn commit_without_change_adds_no_snapshot() {
        // silx commit only stores when the mask differs from the last snapshot.
        let mut w = MaskToolsWidget::new(2, 2);
        w.commit(); // mask unchanged from baseline
        assert!(!w.can_undo());
    }

    #[test]
    fn undo_then_redo_round_trips_one_change() {
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![1, 0, 0, 0];
        w.commit();
        assert!(w.can_undo());

        assert!(w.undo());
        assert_eq!(w.mask, vec![0, 0, 0, 0]); // back to baseline
        assert!(!w.can_undo());
        assert!(w.can_redo());

        assert!(w.redo());
        assert_eq!(w.mask, vec![1, 0, 0, 0]); // change restored
        assert!(!w.can_redo());
    }

    #[test]
    fn new_commit_after_undo_clears_redo() {
        // silx commit resets the redo stack when a new action is performed.
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![1, 0, 0, 0];
        w.commit();
        assert!(w.undo());
        assert!(w.can_redo());

        // A different change committed after the undo invalidates redo.
        w.mask = vec![2, 0, 0, 0];
        w.commit();
        assert!(!w.can_redo());
        assert!(!w.redo());
    }

    #[test]
    fn history_is_bounded_to_depth() {
        // silx historyDepth=10: history holds at most `depth` snapshots, so
        // the oldest are trimmed and undo walks back depth-1 states.
        let depth = DEFAULT_HISTORY_DEPTH;
        let mut w = MaskToolsWidget::new(1, 1);

        // Commit `depth + 5` distinct states (level 1..=depth+5).
        for level in 1..=(depth + 5) as u8 {
            w.mask = vec![level];
            w.commit();
        }
        let last = (depth + 5) as u8;
        assert_eq!(w.mask, vec![last]);

        // Undo as far as possible: exactly depth-1 steps remain in history.
        let mut undos = 0;
        while w.undo() {
            undos += 1;
        }
        assert_eq!(undos, depth - 1);
        // The oldest retained snapshot is `last - (depth - 1)`, not the
        // original baseline (which was trimmed off the front).
        assert_eq!(w.mask, vec![last - (depth as u8 - 1)]);
    }

    #[test]
    fn invert_swaps_zero_and_current_level_only() {
        // silx BaseMask.invert(level): 0 <-> level, other levels untouched.
        let mut w = MaskToolsWidget::new(4, 1);
        w.mask = vec![0, 1, 2, 0];
        w.level = 1;
        w.invert();
        // 0 -> 1, original 1 -> 0, level 2 stays.
        assert_eq!(w.mask, vec![1, 0, 2, 1]);
    }

    /// Render a mask buffer as a `height * width` grid of 0/1 for comparison.
    fn grid(mask: &[bool], width: usize) -> Vec<Vec<u8>> {
        mask.chunks(width)
            .map(|row| row.iter().map(|&b| b as u8).collect())
            .collect()
    }

    #[test]
    fn rectangle_fill_is_inclusive_of_both_edges() {
        // silx updateRectangle slices [row : row+height+1, col : col+width+1],
        // so a height/width of 1 covers 2 rows and 2 columns.
        let mut w = MaskToolsWidget::new(4, 4);
        w.update_rectangle(3, 1, 1, 1, 1, true);
        let expected: Vec<u8> = vec![
            0, 0, 0, 0, //
            0, 3, 3, 0, //
            0, 3, 3, 0, //
            0, 0, 0, 0, //
        ];
        assert_eq!(w.mask, expected);
    }

    #[test]
    fn rect_params_to_cells_matches_silx_truncation() {
        // silx _plotDrawEvent rectangle (origin 0, scale 1): row=int(y),
        // col=int(x), height=int(|height|), width=int(|width|); int() truncates
        // toward zero. (x, y) is the min corner.
        // (2.7, 3.2) corner, width 4.9, height 1.1 ->
        // row=int(3.2)=3, col=int(2.7)=2, height=int(1.1)=1, width=int(4.9)=4.
        assert_eq!(rect_params_to_cells(2.7, 3.2, 4.9, 1.1), (3, 2, 1, 4));
        // Negative corner truncates toward zero (silx int(), not floor):
        // int(-0.5) == 0.
        assert_eq!(rect_params_to_cells(-0.5, -0.5, 2.0, 2.0), (0, 0, 2, 2));
    }

    #[test]
    fn fill_from_draw_rectangle_masks_and_commits() {
        // A finished rectangle draw masks the current level over the converted
        // cells and commits to the undo history (silx _plotDrawEvent ->
        // updateRectangle -> commit). Rectangle min corner (2, 3), width 4,
        // height 1 -> rows 3..=4, cols 2..=6.
        let mut w = MaskToolsWidget::new(10, 10);
        w.level = 1;
        w.fill_from_draw(
            &DrawParams::Rectangle {
                x: 2.0,
                y: 3.0,
                width: 4.0,
                height: 1.0,
            },
            true,
        );
        for r in 3..=4 {
            for c in 2..=6 {
                assert_eq!(
                    w.mask[(r * 10 + c) as usize],
                    1,
                    "cell ({r}, {c}) should be masked"
                );
            }
        }
        // Cells just outside the rectangle stay unmasked.
        assert_eq!(w.mask[(2 * 10 + 2) as usize], 0, "row above must be clear");
        assert_eq!(w.mask[(5 * 10 + 2) as usize], 0, "row below must be clear");
        assert_eq!(w.mask[(3 * 10 + 7) as usize], 0, "col right must be clear");
        // The fill is committed (undo available).
        assert!(w.can_undo(), "fill_from_draw must commit to undo history");
    }

    #[test]
    fn transparency_follows_the_silx_slider_steps() {
        // silx `transparencySlider.setRange(3, 10)`, value / maximum: the
        // overlay is never more transparent than 0.3, in steps of 0.1.
        let mut w = MaskToolsWidget::new(2, 2);
        for (set, want) in [(0.0, 3), (0.2, 3), (0.5, 5), (0.84, 8), (2.0, 10)] {
            w.set_transparency(set);
            assert!(
                (w.transparency() - want as f32 / 10.0).abs() < 1e-6,
                "{set} -> {}",
                w.transparency()
            );
        }
    }

    #[test]
    fn mask_file_directory_falls_back_to_the_current_directory() {
        // silx `maskFileDir`: starts at `QDir.current()` and falls back to it
        // whenever the stored path is not a directory.
        let cwd = std::env::current_dir().unwrap();
        let mut w = MaskToolsWidget::new(2, 2);
        assert_eq!(w.mask_file_directory(), cwd);
        w.set_mask_file_directory(Some("/definitely/not/a/dir".into()));
        assert_eq!(w.mask_file_directory(), cwd);
        w.set_mask_file_directory(Some(std::env::temp_dir()));
        assert_eq!(w.mask_file_directory(), std::env::temp_dir());
    }

    #[test]
    fn mask_colors_lists_the_set_colors_per_level() {
        // silx `getMaskColors`: a 256 x 3 float array of the colors set by
        // the user, zero for levels without one.
        let mut w = MaskToolsWidget::new(2, 2);
        w.set_mask_colors([255, 0, 0], Some(3));
        let colors = w.mask_colors();
        assert_eq!(colors.len(), 256);
        assert_eq!(colors[3], [1.0, 0.0, 0.0]);
        assert_eq!(colors[4], [0.0, 0.0, 0.0]);
        w.set_mask_colors([0, 255, 0], None);
        assert!(w.mask_colors().iter().all(|c| *c == [0.0, 1.0, 0.0]));
    }

    #[test]
    fn reset_mask_colors_resets_every_level_and_keeps_the_given_colors() {
        // silx `resetMaskColors(2)` sets every `_defaultColors` flag and
        // leaves `_overlayColors` as they were (_BaseMaskToolsWidget.py:
        // 1018-1030): level 3 shows the default color again, and
        // getMaskColors still lists red at level 2.
        let mut w = MaskToolsWidget::new(2, 2);
        w.set_mask_colors([255, 0, 0], Some(2));
        w.set_mask_colors([0, 255, 0], Some(3));
        w.reset_mask_colors();
        w.level = 3;
        assert_eq!(w.current_mask_color(), w.color);
        assert_eq!(w.mask_colors()[2], [1.0, 0.0, 0.0]);
        assert_eq!(w.mask_colors()[3], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn reset_geometry_resets_history_only_for_a_new_shape() {
        // silx `BaseMask.reset`: `if shapeChanged: self.resetHistory()`.
        let mut w = MaskToolsWidget::new(2, 2);
        w.update_points(1, &[0], &[0], true);
        w.commit();
        w.reset_geometry(2, 2);
        assert!(w.selection_mask().iter().all(|&c| c == 0));
        assert!(w.can_undo());
        w.reset_geometry(3, 2);
        assert!(!w.can_undo());
    }

    #[test]
    fn pencil_follows_the_mask_unmask_state() {
        // silx pencil: `doMask = maskStateGroup.checkedId() == 1`, so the
        // "Unmask" radio makes the pencil erase.
        let mut w = MaskToolsWidget::new(2, 2);
        w.active_tool = MaskTool::Pencil;
        assert!(w.brush_masks());
        w.mask_state = false;
        assert!(!w.brush_masks());
    }

    #[test]
    fn effective_do_mask_xors_base_with_ctrl() {
        // silx `_isMasking()`: doMask = base, inverted while Ctrl is held.
        assert!(
            MaskToolsWidget::effective_do_mask(true, false),
            "mask, no ctrl"
        );
        assert!(
            !MaskToolsWidget::effective_do_mask(true, true),
            "mask + ctrl -> unmask"
        );
        assert!(
            !MaskToolsWidget::effective_do_mask(false, false),
            "unmask, no ctrl"
        );
        assert!(
            MaskToolsWidget::effective_do_mask(false, true),
            "unmask + ctrl -> mask"
        );
    }

    #[test]
    fn fill_from_draw_unmasks_when_do_mask_false() {
        // A shape draw with do_mask=false clears the current level over its
        // cells (silx Unmask state / Ctrl-inverted Mask state). Mask a
        // rectangle first, then unmask a sub-rectangle and confirm the overlap
        // is cleared while the rest stays masked.
        let mut w = MaskToolsWidget::new(10, 10);
        w.level = 1;
        w.fill_from_draw(
            &DrawParams::Rectangle {
                x: 2.0,
                y: 3.0,
                width: 4.0,
                height: 1.0,
            },
            true,
        );
        // Unmask a 1x1 cell inside the masked band (col 4, row 3).
        w.fill_from_draw(
            &DrawParams::Rectangle {
                x: 4.0,
                y: 3.0,
                width: 0.0,
                height: 0.0,
            },
            false,
        );
        assert_eq!(w.mask[(3 * 10 + 4) as usize], 0, "unmasked cell is cleared");
        assert_eq!(
            w.mask[(3 * 10 + 2) as usize],
            1,
            "neighbouring masked cell is untouched"
        );
    }

    #[test]
    fn fill_from_draw_ignores_unwired_shapes() {
        // Only wired shapes (gated by MaskTool::draw_mode) reach fill_from_draw;
        // an unwired param kind is a no-op and does not commit.
        let mut w = MaskToolsWidget::new(4, 4);
        w.fill_from_draw(&DrawParams::Point { x: 1.0, y: 1.0 }, true);
        assert!(w.mask.iter().all(|&v| v == 0));
        assert!(!w.can_undo(), "a no-op fill must not commit");
    }

    #[test]
    fn ellipse_params_to_cells_maps_axes_to_row_col() {
        // DrawParams::Ellipse semi_axes = (x_semi, y_semi); silx maps the y/row
        // semi-axis to radius_r and the x/col semi-axis to radius_c, and casts
        // the center to int64 (truncate toward zero); radii stay float.
        // center (5.7, 4.2), semi_axes (x=3.0, y=2.0) ->
        // crow=int(4.2)=4, ccol=int(5.7)=5, radius_r=2.0, radius_c=3.0.
        let (crow, ccol, rr, rc) = ellipse_params_to_cells((5.7, 4.2), (3.0, 2.0));
        assert_eq!((crow, ccol), (4, 5));
        assert_eq!((rr, rc), (2.0_f32, 3.0_f32));
    }

    #[test]
    fn fill_from_draw_ellipse_masks_and_commits() {
        // A finished ellipse draw masks an ellipse wider in columns than rows
        // (semi_axes x=3 > y=2) and commits to the undo history.
        let mut w = MaskToolsWidget::new(12, 12);
        w.level = 1;
        w.fill_from_draw(
            &DrawParams::Ellipse {
                center: (5.0, 5.0),
                semi_axes: (3.0, 2.0),
            },
            true,
        );
        let at = |r: i64, c: i64| w.mask[(r * 12 + c) as usize];
        assert_eq!(at(5, 5), 1, "center is masked");
        // radius_c = 3 (col) > radius_r = 2 (row): a col offset of 2 is inside,
        // the same row offset lands on the (strictly excluded) boundary.
        assert_eq!(at(5, 7), 1, "col offset 2 (< col radius 3) is masked");
        assert_eq!(
            at(7, 5),
            0,
            "row offset 2 (== row radius 2) is excluded (strict <)"
        );
        assert!(w.can_undo(), "fill_from_draw must commit");
    }

    #[test]
    fn polygon_vertices_to_cells_swaps_xy_to_row_col() {
        // silx: vertices (x, y) -> astype(int64)[:, (1, 0)] =
        // (row = int(y), col = int(x)); int() truncates toward zero.
        let cells = polygon_vertices_to_cells(&[(1.7, 2.3), (4.9, 0.1), (-0.5, 3.8)]);
        assert_eq!(cells, vec![(2, 1), (0, 4), (3, 0)]);
    }

    #[test]
    fn fill_from_draw_polygon_masks_interior_and_commits() {
        // A square polygon given in data (x, y) corners; the converter swaps to
        // (row, col) and the scanline fill masks the interior. Verifying an
        // interior cell is masked and exterior corners are not also confirms
        // the x/y -> row/col swap (a wrong swap would shift the square).
        let mut w = MaskToolsWidget::new(6, 6);
        w.level = 1;
        w.fill_from_draw(
            &DrawParams::Polygon {
                vertices: vec![(1.0, 1.0), (4.0, 1.0), (4.0, 4.0), (1.0, 4.0)],
            },
            true,
        );
        let at = |r: i64, c: i64| w.mask[(r * 6 + c) as usize];
        assert_eq!(at(2, 2), 1, "interior cell is masked");
        assert_eq!(at(0, 0), 0, "exterior corner stays unmasked");
        assert_eq!(at(5, 5), 0, "exterior corner stays unmasked");
        assert!(w.can_undo(), "fill_from_draw must commit");
    }

    #[test]
    fn polygon_fill_ignores_the_repeated_closing_vertex() {
        // A finished draw repeats the first point (silx `closePolygon`).
        let fill = |vertices: Vec<(f64, f64)>| {
            let mut w = MaskToolsWidget::new(6, 6);
            w.level = 1;
            w.fill_from_draw(&DrawParams::Polygon { vertices }, true);
            w.mask.clone()
        };
        let open = vec![(1.0, 1.0), (4.0, 1.0), (4.0, 4.0), (1.0, 4.0)];
        let mut closed = open.clone();
        closed.push(open[0]);
        assert_eq!(fill(closed), fill(open));
    }

    #[test]
    fn rectangle_fill_clips_to_image_and_skips_fully_outside() {
        // Top-left corner outside image: clipped to the in-image part.
        // row=-1, height=2 -> slice [0 : -1+2+1] = [0:2] (rows 0,1).
        let mut w = MaskToolsWidget::new(3, 3);
        w.update_rectangle(2, -1, -1, 2, 2, true);
        let expected: Vec<u8> = vec![
            2, 2, 0, //
            2, 2, 0, //
            0, 0, 0, //
        ];
        assert_eq!(w.mask, expected);

        // Fully above/left (row + height <= 0): no-op (silx early return).
        let mut w2 = MaskToolsWidget::new(3, 3);
        w2.update_rectangle(2, -5, 0, 1, 1, true);
        assert!(w2.mask.iter().all(|&v| v == 0));
    }

    #[test]
    fn rectangle_unmask_only_clears_current_level() {
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![1, 2, 1, 2];
        // Unmask level 1 over the whole image: only level-1 pixels clear.
        w.update_rectangle(1, 0, 0, 1, 1, false);
        assert_eq!(w.mask, vec![0, 2, 0, 2]);
    }

    #[test]
    fn polygon_fills_triangle_interior() {
        // silx test_shapes "concave polygon" reference on a 6x8 mask.
        let vertices = [(1, 1), (4, 3), (1, 5), (2, 3)];
        let mask = polygon_fill_mask(&vertices, 6, 8);
        let expected = vec![
            vec![0, 0, 0, 0, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0, 0, 0],
            vec![0, 0, 1, 1, 1, 0, 0, 0],
            vec![0, 0, 0, 1, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0, 0, 0],
        ];
        assert_eq!(grid(&mask, 8), expected);
    }

    #[test]
    fn polygon_clips_when_partly_outside_image() {
        // silx test_shapes "concave polygon partly outside mask" on a 8x6 mask.
        let vertices = [(-1, -1), (4, 3), (1, 5), (2, 3)];
        let mask = polygon_fill_mask(&vertices, 8, 6);
        let expected = vec![
            vec![1, 0, 0, 0, 0, 0],
            vec![0, 1, 0, 0, 0, 0],
            vec![0, 0, 1, 1, 1, 0],
            vec![0, 0, 0, 1, 0, 0],
            vec![0, 0, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0],
            vec![0, 0, 0, 0, 0, 0],
        ];
        assert_eq!(grid(&mask, 6), expected);
    }

    #[test]
    fn polygon_surrounding_mask_fills_nothing_on_xor_balance() {
        // silx test_shapes "polygon surrounding mask": self-intersecting
        // bounding strip leaves the 6x6 mask empty under the xor scan.
        let vertices = [
            (-1, -1),
            (-1, 7),
            (7, 7),
            (7, -1),
            (0, -1),
            (8, -2),
            (8, 8),
            (-2, 8),
        ];
        let mask = polygon_fill_mask(&vertices, 6, 6);
        assert!(
            mask.iter().all(|&b| !b),
            "surrounding polygon must be empty"
        );
    }

    #[test]
    fn circle_fill_radius_boundary_is_strict() {
        // silx circle_fill: radius 1 yields only the center (strict `<`).
        let (rows, cols) = circle_fill(0, 0, 1.0);
        assert_eq!((rows, cols), (vec![0], vec![0]));

        // radius 1.5 yields the full 3x3 neighbourhood (silx square3x3).
        let (rows, cols) = circle_fill(0, 0, 1.5);
        let expected_rows = vec![-1, -1, -1, 0, 0, 0, 1, 1, 1];
        let expected_cols = vec![-1, 0, 1, -1, 0, 1, -1, 0, 1];
        assert_eq!(rows, expected_rows);
        assert_eq!(cols, expected_cols);
    }

    #[test]
    fn threshold_below_is_strict() {
        // silx updateBelowThreshold: data < threshold (boundary value excluded).
        let mut w = MaskToolsWidget::new(4, 1);
        let data = [0.0_f64, 1.0, 2.0, 3.0];
        w.update_below_threshold(1, &data, 2.0, true);
        assert_eq!(w.mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn threshold_between_is_inclusive() {
        // silx updateBetweenThresholds: min <= data <= max (bounds included).
        let mut w = MaskToolsWidget::new(5, 1);
        let data = [0.0_f64, 1.0, 2.0, 3.0, 4.0];
        w.update_between_thresholds(1, &data, 1.0, 3.0, true);
        assert_eq!(w.mask, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn threshold_above_is_strict() {
        // silx updateAboveThreshold: data > threshold (boundary value excluded).
        let mut w = MaskToolsWidget::new(4, 1);
        let data = [0.0_f64, 1.0, 2.0, 3.0];
        w.update_above_threshold(1, &data, 2.0, true);
        assert_eq!(w.mask, vec![0, 0, 0, 1]);
    }

    #[test]
    fn threshold_dispatch_maps_bounds_per_mode() {
        // Below -> min, Above -> max, Between -> both (silx _maskBtnClicked).
        let data = [0.0_f64, 1.0, 2.0, 3.0];

        let mut below = MaskToolsWidget::new(4, 1);
        below.update_threshold(&data, Threshold::Below(2.0));
        assert_eq!(below.mask, vec![1, 1, 0, 0]);

        let mut above = MaskToolsWidget::new(4, 1);
        above.update_threshold(&data, Threshold::Above(2.0));
        assert_eq!(above.mask, vec![0, 0, 0, 1]);

        let mut between = MaskToolsWidget::new(4, 1);
        between.update_threshold(&data, Threshold::Between(1.0, 2.0));
        assert_eq!(between.mask, vec![0, 1, 1, 0]);
    }

    #[test]
    fn threshold_modes_follow_silx_group_box_texts_and_fields() {
        // silx _thresholdActionGroupTriggered: the apply button text, and the
        // Min / Max edits shown per mode.
        for (mode, label, min, max) in [
            (ThresholdMode::Below, "Mask below", true, false),
            (ThresholdMode::Between, "Mask between", true, true),
            (ThresholdMode::Above, "Mask above", false, true),
        ] {
            assert_eq!(mode.apply_label(), label);
            assert_eq!((mode.shows_min(), mode.shows_max()), (min, max), "{label}");
        }
    }

    #[test]
    fn threshold_group_shows_mode_buttons_and_only_the_mode_fields() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        for (mode, apply, min, max) in [
            (ThresholdMode::Below, "Mask below", true, false),
            (ThresholdMode::Between, "Mask between", true, true),
            (ThresholdMode::Above, "Mask above", false, true),
        ] {
            m.borrow_mut().threshold.mode = mode;
            let m2 = m.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(400.0, 300.0))
                .build_ui(move |ui| {
                    MaskPanel::show(ui, |p| {
                        m2.borrow_mut()
                            .show_threshold_group(p, &[0.0; 4], true, None);
                    });
                });
            h.run();
            for b in ThresholdMode::ALL.map(ThresholdMode::tooltip) {
                assert!(h.query_by_label(b).is_some(), "{apply}: {b}");
            }
            assert!(h.query_by_label(apply).is_some(), "{apply}");
            for text in ["Below", "Between", "Above"] {
                assert!(h.query_by_label(text).is_none(), "{apply}: text {text}");
            }
            assert_eq!(h.query_by_label("Min:").is_some(), min, "{apply}: Min");
            assert_eq!(h.query_by_label("Max:").is_some(), max, "{apply}: Max");
        }
    }

    #[test]
    fn threshold_buttons_select_the_mode() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        let m2 = m.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(400.0, 300.0))
            .build_ui(move |ui| {
                MaskPanel::show(ui, |p| {
                    m2.borrow_mut()
                        .show_threshold_group(p, &[0.0; 4], true, None);
                });
            });
        h.run();
        h.get_by_label(ThresholdMode::Above.tooltip()).click();
        h.run();
        assert_eq!(m.borrow().threshold.mode, ThresholdMode::Above);
    }

    /// A harness over the threshold group of `m` and the pixels `data`.
    fn threshold_harness(
        m: &std::rc::Rc<std::cell::RefCell<MaskToolsWidget>>,
        data: &'static [f64],
    ) -> egui_kittest::Harness<'static> {
        let colormap = Colormap::new(crate::core::colormap::ColormapName::Gray, 0.0, 1.0);
        colormapped_threshold_harness(m, data, colormap)
    }

    /// [`threshold_harness`] over an image coloured by `colormap`.
    fn colormapped_threshold_harness(
        m: &std::rc::Rc<std::cell::RefCell<MaskToolsWidget>>,
        data: &'static [f64],
        colormap: Colormap,
    ) -> egui_kittest::Harness<'static> {
        let m2 = m.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(400.0, 300.0))
            .build_ui(move |ui| {
                MaskPanel::show(ui, |p| {
                    m2.borrow_mut()
                        .show_threshold_group(p, data, true, Some(&colormap));
                });
            });
        h.run();
        h
    }

    /// silx `_loadRangeFromColormapTriggered` sets each field's text to the
    /// bound's `str()` (MaskToolsWidget.py:885-900), which the apply button
    /// reads back in full.
    #[test]
    fn colormap_range_loads_as_python_str_texts() {
        use crate::widget::form::line_edit_keys::shown;
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(3, 1)));
        m.borrow_mut().threshold.mode = ThresholdMode::Between;
        let data = &[0.123_456_7, 0.123_456_789, 7.0];
        let colormap = Colormap::new(
            crate::core::colormap::ColormapName::Gray,
            0.123_456_789,
            7.0,
        );
        let mut h = colormapped_threshold_harness(&m, data, colormap);
        h.get_by_label("Set min and max values from current colormap range")
            .click();
        h.run();
        assert_eq!(
            (shown(&h, 0), shown(&h, 1)),
            ("0.123456789".into(), "7.0".into())
        );
        h.get_by_label("Mask between").click();
        h.run();
        assert_eq!(m.borrow().mask, vec![0, 1, 1]);
    }

    /// silx `_maskBtnClicked` reads the Min and Max `FloatEdit`s: values typed
    /// in them reach the threshold once the edit is finished.
    #[test]
    fn threshold_fields_commit_typed_values() {
        use crate::widget::form::line_edit_keys::type_into;
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(5, 1)));
        m.borrow_mut().threshold.mode = ThresholdMode::Between;
        let mut h = threshold_harness(&m, &[0.0, 1.0, 2.0, 3.0, 4.0]);
        type_into(&mut h, 0, "1");
        type_into(&mut h, 1, "3");
        h.key_press(egui::Key::Enter);
        h.run();
        h.get_by_label("Mask between").click();
        h.run();
        let w = m.borrow();
        assert_eq!(
            (w.threshold.min.as_str(), w.threshold.max.as_str()),
            ("1", "3")
        );
        assert_eq!(w.mask, vec![0, 1, 1, 1, 0]);
    }

    /// The `FloatEdit` validator turns an Invalid keystroke down and commits
    /// no unfinished number, which the field keeps; `_maskBtnClicked` reads
    /// it by `value()` as 0, which the field then shows (FloatEdit.py:64-69).
    #[test]
    fn threshold_field_rejects_an_invalid_entry() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 1)));
        m.borrow_mut().threshold.min = "5".into();
        let mut h = threshold_harness(&m, &[-1.0, 1.0]);
        type_into(&mut h, 0, "x");
        assert_eq!(shown(&h, 0), "5");
        type_into(&mut h, 0, "1e");
        h.get_by_label("Mask below").click();
        h.run();
        h.run();
        assert_eq!(shown(&h, 0), "0");
        let w = m.borrow();
        assert_eq!(w.threshold.min, "0");
        assert_eq!(w.mask, vec![1, 0]);
    }

    /// `_maskBtnClicked` masks nothing while a field its mode uses is empty
    /// (_BaseMaskToolsWidget.py:1210-1231).
    #[test]
    fn an_empty_threshold_field_masks_nothing() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 1)));
        m.borrow_mut().threshold.min = "5".into();
        let mut h = threshold_harness(&m, &[-1.0, 1.0]);
        type_into(&mut h, 0, "");
        h.key_press(egui::Key::Backspace);
        h.run();
        h.get_by_label("Mask below").click();
        h.run();
        h.run();
        assert_eq!(shown(&h, 0), "");
        let w = m.borrow();
        assert_eq!(w.threshold.min, "");
        assert_eq!(w.mask, vec![0, 0]);
    }

    /// silx compares the image's values with `FloatEdit.value()`, a Python
    /// float (_BaseMaskToolsWidget.py:265-272, FloatEdit.py:62-69): a float64
    /// image is thresholded in float64, finer than float32 resolves.
    #[test]
    fn threshold_compares_float64_values() {
        use crate::widget::form::line_edit_keys::type_into;
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 1)));
        let mut h = threshold_harness(&m, &[1.0, 1.000_000_001]);
        type_into(&mut h, 0, "1.0000000005");
        h.get_by_label("Mask below").click();
        h.run();
        let w = m.borrow();
        assert_eq!(w.threshold.min, "1.0000000005");
        assert_eq!(w.mask, vec![1, 0]);
    }

    #[test]
    fn mask_panel_state_follows_the_active_image() {
        // silx __imageUpdated: enabled iff the image is visible and non-empty;
        // the threshold group only for 2D data.
        let img = |visible, w, h, scalar| {
            Some(MaskImageInfo {
                visible,
                width: w,
                height: h,
                scalar,
            })
        };
        use MaskPanelState::*;
        assert_eq!(MaskPanelState::for_image(None), Disabled);
        assert_eq!(MaskPanelState::for_image(img(false, 2, 2, true)), Disabled);
        assert_eq!(MaskPanelState::for_image(img(true, 0, 2, true)), Disabled);
        assert_eq!(MaskPanelState::for_image(img(true, 2, 0, true)), Disabled);
        assert_eq!(MaskPanelState::for_image(img(true, 2, 2, true)), Full);
        assert_eq!(
            MaskPanelState::for_image(img(true, 2, 2, false)),
            NoThreshold
        );
        assert!(NoThreshold.panel_enabled() && !NoThreshold.threshold_enabled());
        assert!(!Disabled.panel_enabled() && Full.threshold_enabled());
    }

    #[test]
    fn threshold_state_defaults_match_silx_group_box() {
        // silx _initThresholdGroupBox: belowThresholdAction is checked by
        // default and both line edits start at 0.
        let w = MaskToolsWidget::new(4, 1);
        assert_eq!(w.threshold.mode, ThresholdMode::Below);
        assert_eq!(
            (w.threshold.min.as_str(), w.threshold.max.as_str()),
            ("0", "0")
        );
    }

    #[test]
    fn threshold_unmask_only_clears_current_level() {
        // silx updateStencil unmask branch: clears pixels at `level` & stencil.
        let mut w = MaskToolsWidget::new(4, 1);
        w.mask = vec![1, 2, 1, 2];
        let data = [0.0_f64, 1.0, 2.0, 3.0];
        // Unmask level 1 below threshold 3: covers idx 0,1,2; only level-1 clear.
        w.update_below_threshold(1, &data, 3.0, false);
        assert_eq!(w.mask, vec![0, 2, 0, 2]);
    }

    #[test]
    fn line_coords_diagonal_hits_every_cell() {
        // silx draw_line: Bresenham diagonal includes both endpoints with no
        // gaps. (row, col) order for a 45-degree line is the identity diagonal.
        let (rows, cols) = line_coords(0, 0, 3, 3, 1);
        assert_eq!(rows, vec![0, 1, 2, 3]);
        assert_eq!(cols, vec![0, 1, 2, 3]);
    }

    #[test]
    fn line_coords_single_point_is_degenerate() {
        // silx draw_line: dcol == 0 and drow == 0 returns the single point,
        // width ignored.
        let (rows, cols) = line_coords(2, 5, 2, 5, 7);
        assert_eq!(rows, vec![2]);
        assert_eq!(cols, vec![5]);
    }

    #[test]
    fn line_coords_width_thickens_minor_axis() {
        // silx draw_line: width draws `width` parallel pixels offset back by
        // (width-1)/2 on the minor axis. A horizontal width-2 line covers two
        // adjacent rows along the whole span.
        let (rows, cols) = line_coords(1, 0, 1, 3, 2);
        assert_eq!(rows, vec![1, 2, 1, 2, 1, 2, 1, 2]);
        assert_eq!(cols, vec![0, 0, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn draw_line_fills_gap_left_by_a_fast_drag() {
        // The pencil drag interpolates between sampled positions so a jump from
        // (0,0) to (3,3) leaves no unmasked cells along the diagonal.
        let mut w = MaskToolsWidget::new(4, 4);
        w.level = 1;
        // from/to are (col, row) = (x, y).
        w.draw_line((0, 0), (3, 3), 1);
        let expected: Vec<u8> = vec![
            1, 0, 0, 0, //
            0, 1, 0, 0, //
            0, 0, 1, 0, //
            0, 0, 0, 1, //
        ];
        assert_eq!(w.mask, expected);
    }

    #[test]
    fn update_line_eraser_clears_only_current_level() {
        // silx updateLine with mask=False unmasks only cells already at level.
        let mut w = MaskToolsWidget::new(4, 4);
        // Pre-fill the diagonal with mixed levels: (0,0)->1, (1,1)->2, etc.
        w.mask[0] = 1; // (0,0)
        w.mask[5] = 2; // (1,1)
        w.mask[10] = 1; // (2,2)
        w.mask[15] = 1; // (3,3)
        // Erase level 1 along the diagonal: only the level-1 cells clear.
        w.update_line(1, (0, 0), (3, 3), 1, false);
        let expected: Vec<u8> = vec![
            0, 0, 0, 0, //
            0, 2, 0, 0, //
            0, 0, 0, 0, //
            0, 0, 0, 0, //
        ];
        assert_eq!(w.mask, expected);
    }

    #[test]
    fn pencil_stroke_interpolates_between_fast_drag_samples() {
        // A pencil drag that jumps from cell (0,0) to (3,3) in one frame must
        // interpolate: paint_pencil_point draws update_line from the previous
        // sample so the diagonal is continuous, unlike a per-frame point brush
        // that would leave (1,1) and (2,2) unmasked. (Mirrors silx updateLine
        // when _lastPencilPos != current, MaskToolsWidget.py:856-869.)
        let mut w = MaskToolsWidget::new(4, 4);
        w.level = 1;
        w.active_tool = MaskTool::Pencil;
        // First sample: disk only (no previous anchor).
        w.paint_pencil_point(0, 0, true);
        // Second sample, far jump: line (0,0)->(3,3) fills the diagonal.
        w.paint_pencil_point(3, 3, true);
        let expected: Vec<u8> = vec![
            1, 0, 0, 0, //
            0, 1, 0, 0, //
            0, 0, 1, 0, //
            0, 0, 0, 1, //
        ];
        assert_eq!(w.mask, expected);
    }

    #[test]
    fn ending_a_stroke_prevents_connecting_to_the_next() {
        // After a stroke ends (button released / new click), the next sample
        // must not draw a line back to the previous stroke's last cell. Width-1
        // column: paint row 0, end the stroke, paint row 3 -> rows 1 and 2 stay
        // unmasked (a fresh stroke), whereas an un-reset anchor would fill them.
        // (Mirrors silx resetting _lastPencilPos to None on drawingFinished.)
        let mut w = MaskToolsWidget::new(1, 4); // width 1, height 4
        w.level = 1;
        w.active_tool = MaskTool::Pencil;
        w.paint_pencil_point(0, 0, true);
        w.end_pencil_stroke();
        w.paint_pencil_point(3, 0, true);
        assert_eq!(w.mask, vec![1, 0, 0, 1]);
    }

    #[test]
    fn mask_not_finite_masks_nan_and_infinities_only() {
        // silx updateNotFinite: ~isfinite masks NaN, +inf, -inf; finite values
        // (including 0.0 and very large/small finite values) are untouched.
        let mut w = MaskToolsWidget::new(6, 1);
        w.level = 1;
        let data = [
            0.0_f64,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            -1.5,
        ];
        w.mask_not_finite(&data);
        assert_eq!(w.mask, vec![0, 1, 1, 1, 0, 0]);
    }

    #[test]
    fn mask_not_finite_uses_current_level() {
        // The mask is written at the widget's current level, not always 1.
        let mut w = MaskToolsWidget::new(2, 1);
        w.level = 7;
        let data = [f64::NAN, 3.0];
        w.mask_not_finite(&data);
        assert_eq!(w.mask, vec![7, 0]);
    }

    #[test]
    fn npy_round_trips_through_memory() {
        // Save the mask to an in-memory buffer, then load it into a fresh
        // widget of the same shape: same-shape load returns false (no resize)
        // and the mask is bit-identical.
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 3, 4, 5];

        let mut buf = Vec::new();
        src.write_npy(&mut buf).unwrap();

        // The preamble (magic..newline) must be a multiple of 64 bytes, then 6
        // data bytes follow.
        assert_eq!(&buf[0..6], b"\x93NUMPY");
        assert_eq!(buf.len() % 64, 6);

        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.read_npy(buf.as_slice()).unwrap();
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn npy_load_crops_larger_mask() {
        // Loaded mask 3x3 into a 2x2 widget: crop to top-left 2x2, report a
        // resize. silx setSelectionMask: resizedMask[:h, :w] = mask[:h, :w].
        let mut big = MaskToolsWidget::new(3, 3);
        big.mask = vec![
            1, 2, 3, //
            4, 5, 6, //
            7, 8, 9, //
        ];
        let mut buf = Vec::new();
        big.write_npy(&mut buf).unwrap();

        let mut small = MaskToolsWidget::new(2, 2);
        let resized = small.read_npy(buf.as_slice()).unwrap();
        assert!(resized.is_some(), "shape mismatch must report a resize");
        // Top-left 2x2 of the 3x3 source.
        assert_eq!(small.mask, vec![1, 2, 4, 5]);
    }

    #[test]
    fn npy_load_pads_smaller_mask() {
        // Loaded mask 2x2 into a 3x3 widget: pad with zeros, report a resize.
        let mut small = MaskToolsWidget::new(2, 2);
        small.mask = vec![1, 2, 3, 4];
        let mut buf = Vec::new();
        small.write_npy(&mut buf).unwrap();

        let mut big = MaskToolsWidget::new(3, 3);
        let resized = big.read_npy(buf.as_slice()).unwrap();
        assert!(resized.is_some());
        assert_eq!(
            big.mask,
            vec![
                1, 2, 0, //
                3, 4, 0, //
                0, 0, 0, //
            ]
        );
    }

    #[test]
    fn npy_load_casts_float64_to_uint8_like_silx() {
        // silx: numpy.asarray(mask, dtype=numpy.uint8) truncates 2.9 to 2.
        let header = b"{'descr': '<f8', 'fortran_order': False, 'shape': (1, 1), }";
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x93NUMPY");
        buf.extend_from_slice(&[1u8, 0u8]);
        buf.extend_from_slice(&(header.len() as u16).to_le_bytes());
        buf.extend_from_slice(header);
        buf.extend_from_slice(&2.9f64.to_le_bytes());

        let mut w = MaskToolsWidget::new(1, 1);
        w.read_npy(buf.as_slice()).unwrap();
        assert_eq!(w.mask, vec![2]);
    }

    #[test]
    fn npy_load_commits_history() {
        // A successful load commits a snapshot so it can be undone.
        let mut src = MaskToolsWidget::new(2, 1);
        src.mask = vec![1, 1];
        let mut buf = Vec::new();
        src.write_npy(&mut buf).unwrap();

        let mut dst = MaskToolsWidget::new(2, 1);
        assert!(!dst.can_undo());
        dst.read_npy(buf.as_slice()).unwrap();
        assert_eq!(dst.mask, vec![1, 1]);
        assert!(dst.can_undo(), "load must commit to history");
    }

    #[test]
    fn save_mask_npy_then_load_mask_npy_round_trips_via_path_string() {
        // The in-app path-string API round-trips a small mask through a real
        // file: save_mask_npy writes the .npy, load_mask_npy reads it back into
        // a fresh same-shape widget bit-identically (no resize).
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 200, 254, 255];

        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_mask_roundtrip_{}.npy", std::process::id()));
        let path_str = path.to_str().expect("utf-8 temp path").to_string();

        src.save_mask_npy(&path_str).expect("save");
        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.load_mask_npy(&path_str).expect("load");
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 200, 254, 255]);

        // The on-disk bytes are exactly what the single-owner encoder produces.
        let on_disk = std::fs::read(&path_str).expect("read back file");
        let expected = crate::render::save::encode_mask_npy(2, 3, &src.mask);
        assert_eq!(on_disk, expected);

        let _ = std::fs::remove_file(&path_str);
    }

    #[test]
    fn edf_round_trips_via_read_write() {
        // A same-shape EDF write -> read is bit-identical with no resize.
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 200, 254, 255];
        let mut buf = Vec::new();
        src.write_edf(&mut buf).unwrap();

        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.read_edf(buf.as_slice()).unwrap();
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 200, 254, 255]);
        assert!(dst.can_undo(), "load must commit to history");
    }

    #[test]
    fn edf_load_crops_larger_mask() {
        // Loaded 3x3 EDF mask into a 2x2 widget: crop to the top-left 2x2,
        // report a resize (the shared apply_loaded_mask crop/pad owner).
        let mut big = MaskToolsWidget::new(3, 3);
        big.mask = vec![
            1, 2, 3, //
            4, 5, 6, //
            7, 8, 9, //
        ];
        let mut buf = Vec::new();
        big.write_edf(&mut buf).unwrap();

        let mut small = MaskToolsWidget::new(2, 2);
        let resized = small.read_edf(buf.as_slice()).unwrap();
        assert!(resized.is_some(), "shape mismatch must report a resize");
        assert_eq!(small.mask, vec![1, 2, 4, 5]);
    }

    #[test]
    fn tiff_round_trips_via_read_write() {
        // A same-shape TIFF write -> read is bit-identical with no resize.
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 200, 254, 255];
        let mut buf = Vec::new();
        src.write_tiff(&mut buf).unwrap();

        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.read_tiff(buf.as_slice()).unwrap();
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 200, 254, 255]);
        assert!(dst.can_undo(), "load must commit to history");
    }

    #[test]
    fn tiff_load_crops_larger_mask() {
        // Loaded 3x3 TIFF mask into a 2x2 widget: crop to the top-left 2x2 and
        // report a resize (the shared apply_loaded_mask crop/pad owner).
        let mut big = MaskToolsWidget::new(3, 3);
        big.mask = vec![
            1, 2, 3, //
            4, 5, 6, //
            7, 8, 9, //
        ];
        let mut buf = Vec::new();
        big.write_tiff(&mut buf).unwrap();

        let mut small = MaskToolsWidget::new(2, 2);
        let resized = small.read_tiff(buf.as_slice()).unwrap();
        assert!(resized.is_some(), "shape mismatch must report a resize");
        assert_eq!(small.mask, vec![1, 2, 4, 5]);
    }

    #[test]
    fn msk_round_trips_as_binary_via_read_write() {
        // fit2d .msk is a binary format: multi-level mask values collapse to 1
        // on write and read back as 1. Same shape -> no resize.
        let mut src = MaskToolsWidget::new(5, 2); // width 5, height 2
        src.mask = vec![0, 3, 0, 250, 1, /**/ 0, 0, 7, 0, 0];
        let mut buf = Vec::new();
        src.write_msk(&mut buf).unwrap();

        let mut dst = MaskToolsWidget::new(5, 2);
        let resized = dst.read_msk(buf.as_slice()).unwrap();
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 0, 1, 1, /**/ 0, 0, 1, 0, 0]);
        assert!(dst.can_undo(), "load must commit to history");
    }

    #[test]
    fn msk_load_crops_larger_mask() {
        // A 3x3 .msk loaded into a 2x2 widget crops to the top-left 2x2 (binary)
        // and reports a resize (the shared apply_loaded_mask crop/pad owner).
        let mut big = MaskToolsWidget::new(3, 3);
        big.mask = vec![
            1, 0, 9, //
            0, 5, 0, //
            7, 0, 2, //
        ];
        let mut buf = Vec::new();
        big.write_msk(&mut buf).unwrap();

        let mut small = MaskToolsWidget::new(2, 2);
        let resized = small.read_msk(buf.as_slice()).unwrap();
        assert!(resized.is_some(), "shape mismatch must report a resize");
        assert_eq!(small.mask, vec![1, 0, 0, 1]);
    }

    fn h5_temp_path(tag: &str) -> String {
        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_mask_h5_{}_{}.h5", tag, std::process::id()));
        // save_h5 opens in append mode (silx "a"); start from a clean file so a
        // stale dataset from a previous run cannot shadow this test.
        let _ = std::fs::remove_file(&path);
        path.to_str().expect("utf-8 temp path").to_string()
    }

    #[test]
    fn h5_round_trips_via_save_load() {
        // A same-shape HDF5 write -> auto-load is bit-identical with no resize.
        let path = h5_temp_path("roundtrip");
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 200, 254, 255];
        src.save_h5(&path).expect("save h5");

        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.load_h5(&path).expect("load h5");
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 200, 254, 255]);
        assert!(dst.can_undo(), "load must commit to history");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_load_crops_larger_mask() {
        // A 3x3 HDF5 mask loaded into a 2x2 widget crops to the top-left 2x2 and
        // reports a resize (the shared apply_loaded_mask crop/pad owner).
        let path = h5_temp_path("crop");
        let mut big = MaskToolsWidget::new(3, 3);
        big.mask = vec![
            1, 2, 3, //
            4, 5, 6, //
            7, 8, 9, //
        ];
        big.save_h5(&path).expect("save h5");

        let mut small = MaskToolsWidget::new(2, 2);
        let resized = small.load_h5(&path).expect("load h5");
        assert!(resized.is_some(), "shape mismatch must report a resize");
        assert_eq!(small.mask, vec![1, 2, 4, 5]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_enumerates_then_loads_named_dataset() {
        // The dataset-selection mechanism: a saved mask is enumerated by full path
        // and loaded back by that explicit name (silx _selectDataset + _loadFromHdf5).
        let path = h5_temp_path("select");
        let mut src = MaskToolsWidget::new(2, 2);
        src.mask = vec![10, 20, 30, 40];
        src.save_h5(&path).expect("save h5");

        let datasets = src.mask_datasets(&path).expect("enumerate datasets");
        assert_eq!(datasets, vec!["mask".to_string()]);

        let mut dst = MaskToolsWidget::new(2, 2);
        let resized = dst
            .load_h5_dataset(&path, &datasets[0])
            .expect("load named dataset");
        assert!(resized.is_none());
        assert_eq!(dst.mask, vec![10, 20, 30, 40]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_save_append_preserves_existing_dataset() {
        // silx "a" mode: saving the mask into an existing HDF5 file keeps the
        // other datasets already in it (open_rw, not truncate). Seed an unrelated
        // 2D dataset, save the mask, then both must survive and read back intact.
        use crate::render::save::{read_mask_hdf5, write_mask_hdf5};
        let path = h5_temp_path("append");
        let pathbuf = std::path::Path::new(&path);
        write_mask_hdf5(pathbuf, "keep", 2, 2, &[5, 6, 7, 8]).expect("seed keep dataset");

        let mut src = MaskToolsWidget::new(2, 2);
        src.mask = vec![10, 20, 30, 40];
        src.save_h5(&path).expect("append mask into existing file");

        let mut datasets = src.mask_datasets(&path).expect("enumerate datasets");
        datasets.sort();
        assert_eq!(
            datasets,
            vec!["keep".to_string(), "mask".to_string()],
            "append must preserve the pre-existing dataset alongside the mask"
        );
        let (_, _, keep) = read_mask_hdf5(pathbuf, "keep").expect("read preserved dataset");
        assert_eq!(
            keep,
            vec![5, 6, 7, 8],
            "pre-existing data must be untouched"
        );
        let (_, _, mask) = read_mask_hdf5(pathbuf, "mask").expect("read appended mask");
        assert_eq!(mask, vec![10, 20, 30, 40]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_resave_overwrites_existing_mask_dataset() {
        // silx deletes an existing dataset at the path before recreating it: a
        // second save to the same file must replace the mask, not error on a
        // duplicate name or leave the stale data.
        let path = h5_temp_path("resave");
        let mut first = MaskToolsWidget::new(2, 2);
        first.mask = vec![1, 1, 1, 1];
        first.save_h5(&path).expect("first save");

        let mut second = MaskToolsWidget::new(2, 2);
        second.mask = vec![9, 8, 7, 6];
        second.save_h5(&path).expect("re-save overwrites mask");

        let mut dst = MaskToolsWidget::new(2, 2);
        dst.load_h5(&path).expect("load h5");
        assert_eq!(dst.mask, vec![9, 8, 7, 6], "re-save must replace the mask");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_picker_load_lists_datasets_seeds_first_and_loads_choice() {
        // The load picker (silx _selectDataset LoadMode): begin_h5_load parks a
        // Load picker listing every 2D dataset seeded to the first (sorted);
        // apply_h5_pick reads the chosen one.
        let path = h5_temp_path("pickload");
        let pathbuf = std::path::Path::new(&path).to_path_buf();
        let mut src = MaskToolsWidget::new(2, 2);
        src.mask = vec![1, 2, 3, 4];
        src.save_h5(&path).expect("write mask dataset");
        crate::render::save::write_mask_hdf5(&pathbuf, "other", 2, 2, &[9, 9, 9, 9])
            .expect("write other dataset");

        let mut w = MaskToolsWidget::new(2, 2);
        w.begin_h5_load(pathbuf.clone()).expect("begin load");
        let Some(H5Pending::Pick(picker)) = w.pending_h5.take() else {
            panic!("a load pick is pending");
        };
        assert_eq!(picker.mode, H5PickerMode::Load);
        assert_eq!(
            picker.datasets,
            vec!["mask".to_string(), "other".to_string()]
        );
        assert_eq!(
            picker.name, "mask",
            "load seeds to the first dataset (sorted)"
        );

        // Choose the second dataset and confirm.
        let mut choose = picker;
        choose.name = "other".to_string();
        w.apply_h5_pick(&choose);
        assert!(w.message.is_none());
        assert_eq!(w.mask, vec![9, 9, 9, 9]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn h5_picker_save_defaults_to_mask_and_writes_named_dataset() {
        // The save picker (silx _selectDataset SaveMode): begin_h5_save on a new
        // file parks a Save picker (no existing datasets) seeded to silx's
        // default `mask`; apply_h5_pick writes the typed name (leading slash
        // stripped, silx lstrip('/')).
        let path = h5_temp_path("picksave");
        let pathbuf = std::path::Path::new(&path).to_path_buf();
        let mut w = MaskToolsWidget::new(2, 2);
        w.mask = vec![7, 7, 7, 7];
        w.begin_h5_save(pathbuf.clone()).expect("begin save");
        let Some(H5Pending::Pick(mut picker)) = w.pending_h5.take() else {
            panic!("a save pick is pending");
        };
        assert_eq!(picker.mode, H5PickerMode::Save);
        assert!(picker.datasets.is_empty(), "a new file has no datasets yet");
        assert_eq!(picker.name, "mask", "save seeds to silx default 'mask'");

        picker.name = "/custom".to_string();
        w.apply_h5_pick(&picker);
        assert!(w.message.is_none());

        let (_, _, data) =
            crate::render::save::read_mask_hdf5(&pathbuf, "custom").expect("read named dataset");
        assert_eq!(data, vec![7, 7, 7, 7], "slash-stripped name written");
        let _ = std::fs::remove_file(&path);
    }

    /// silx `_saveToHdf5` asks "Confirm overwrite" when the picked dataset
    /// exists (MaskToolsWidget.py:158-168): No, Escape and the close button
    /// keep the file's dataset without a box, Yes replaces it; a new name
    /// saves without asking.
    #[test]
    fn an_existing_dataset_is_overwritten_only_on_yes() {
        use egui_kittest::kittest::Queryable;
        let path = h5_temp_path("overwrite");
        let pathbuf = std::path::PathBuf::from(&path);
        let mut old = MaskToolsWidget::new(2, 2);
        old.mask = vec![1, 0, 0, 0];
        old.save_h5(&path).unwrap();
        let stored = || {
            crate::render::save::read_mask_hdf5(&pathbuf, "mask")
                .unwrap()
                .2
        };
        let w = std::rc::Rc::new(std::cell::RefCell::new(MaskToolsWidget::new(2, 2)));
        w.borrow_mut().mask = vec![0, 0, 0, 2];
        let mut h = toolbar_harness(&w);
        let question = "Do you want to overwrite an existing dataset?";
        for refuse in ["No", "Escape", "Close window"] {
            w.borrow_mut().begin_h5_save(pathbuf.clone()).unwrap();
            h.run();
            h.get_by_label("OK").click();
            h.run();
            h.get_by_label("Confirm overwrite");
            h.get_by_label(question);
            if refuse == "Escape" {
                h.key_press(egui::Key::Escape);
            } else {
                h.get_by_label(refuse).click();
            }
            h.run();
            assert!(h.query_by_label(question).is_none(), "{refuse}");
            assert!(w.borrow().pending_h5.is_none(), "{refuse}");
            assert!(w.borrow().message.is_none(), "{refuse}");
            assert_eq!(stored(), vec![1, 0, 0, 0], "{refuse}");
        }
        w.borrow_mut().begin_h5_save(pathbuf.clone()).unwrap();
        h.run();
        h.get_by_label("OK").click();
        h.run();
        h.get_by_label("Yes").click();
        h.run();
        assert!(w.borrow().message.is_none());
        assert_eq!(stored(), vec![0, 0, 0, 2]);

        w.borrow_mut().begin_h5_save(pathbuf.clone()).unwrap();
        let Some(H5Pending::Pick(mut picker)) = w.borrow_mut().pending_h5.take() else {
            panic!("a save pick is pending");
        };
        picker.name = "fresh".into();
        w.borrow_mut().apply_h5_pick(&picker);
        let fresh = crate::render::save::read_mask_hdf5(&pathbuf, "fresh").map(|m| m.2);
        let _ = std::fs::remove_file(&path);
        assert!(w.borrow().pending_h5.is_none());
        assert_eq!(fresh.unwrap(), vec![0, 0, 0, 2]);
    }

    #[test]
    fn h5_picker_resolved_path_strips_slashes_and_rejects_empty() {
        // silx DatasetDialog._updateUrl new-name rule: lstrip('/'), empty → no
        // selection (OK disabled).
        let p = std::path::PathBuf::from("/tmp/x.h5");
        let mut picker = H5DatasetPicker::for_save(p, Vec::new());
        assert_eq!(picker.resolved_path().as_deref(), Some("mask"));
        picker.name = "/leading/slash".to_string();
        assert_eq!(picker.resolved_path().as_deref(), Some("leading/slash"));
        picker.name = String::new();
        assert_eq!(picker.resolved_path(), None);
        picker.name = "///".to_string();
        assert_eq!(
            picker.resolved_path(),
            None,
            "all-slashes resolves to empty"
        );
    }

    #[test]
    fn save_mask_edf_then_load_mask_edf_round_trips_via_path_string() {
        // The in-app path-string EDF API round-trips through a real file, and
        // the on-disk bytes are exactly what the single-owner encoder produces.
        let mut src = MaskToolsWidget::new(3, 2); // width 3, height 2
        src.mask = vec![0, 1, 2, 200, 254, 255];

        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_mask_roundtrip_{}.edf", std::process::id()));
        let path_str = path.to_str().expect("utf-8 temp path").to_string();

        src.save_mask_edf(&path_str).expect("save");
        let mut dst = MaskToolsWidget::new(3, 2);
        let resized = dst.load_mask_edf(&path_str).expect("load");
        assert!(resized.is_none(), "same shape must not report a resize");
        assert_eq!(dst.mask, vec![0, 1, 2, 200, 254, 255]);

        let on_disk = std::fs::read(&path_str).expect("read back file");
        let expected = crate::render::save::encode_mask_edf(2, 3, &src.mask);
        assert_eq!(on_disk, expected);

        let _ = std::fs::remove_file(&path_str);
    }

    #[test]
    fn ellipse_fill_point_and_extent() {
        // silx ellipse_fill testPoint: radii (1,1) at center yields the center.
        let (rows, cols) = ellipse_fill(1, 1, 1.0, 1.0);
        assert_eq!((rows, cols), (vec![1], vec![1]));

        // silx ellipse_fill testEllipse: (0,0,20,10) has 617 interior points
        // with the row extent wider than the column extent.
        let (rows, cols) = ellipse_fill(0, 0, 20.0, 10.0);
        assert_eq!(rows.len(), 617);
        assert_eq!(cols.len(), 617);
        let row_extent = rows.iter().max().unwrap() - rows.iter().min().unwrap();
        let col_extent = cols.iter().max().unwrap() - cols.iter().min().unwrap();
        assert!(
            row_extent > col_extent,
            "row radius 20 must span wider than col radius 10"
        );
    }

    #[test]
    fn default_overlay_color_is_silx_gray() {
        // silx `_defaultOverlayColor = rgba("gray")` = `#a0a0a4` = (160,160,164)
        // (gui/colors.py:71), opaque.
        let w = MaskToolsWidget::new(2, 2);
        assert_eq!(w.color, Color32::from_rgb(160, 160, 164));
        // silx transparencySlider default 8/10.
        assert_eq!(w.alpha, 0.8);
        // silx `_defaultColors` all True: every level shows the default color.
        assert!(w.colors.default.iter().all(|&d| d));
    }

    #[test]
    fn mask_overlay_rgba_maps_each_level_through_lut() {
        // The overlay is a direct LUT index: level 0 -> transparent, the
        // selected level -> full alpha, other masked levels -> alpha / 2.
        // base gray = silx `rgba("gray")` = `#a0a0a4` (160,160,164), alpha 0.8,
        // selected level 1.
        let lut = crate::core::colormap::mask_overlay_lut(
            [160.0 / 255.0, 160.0 / 255.0, 164.0 / 255.0],
            &[],
            1,
            0.8,
        );
        let mask = vec![0u8, 1, 2, 5, 1, 0];
        let rgba = mask_overlay_rgba(&mask, &lut);
        assert_eq!(rgba.len(), mask.len());
        // level 0 -> transparent (silx line 1008).
        assert_eq!(rgba[0], [0, 0, 0, 0]);
        assert_eq!(rgba[5], [0, 0, 0, 0]);
        // selected level 1 -> full alpha (silx line 1005): 0.8 * 256 -> 204.
        assert_eq!(rgba[1], [160, 160, 164, 204]);
        assert_eq!(rgba[4], [160, 160, 164, 204]);
        // other masked levels -> alpha / 2 (silx line 1002): 0.4 * 256 -> 102.
        assert_eq!(rgba[2], [160, 160, 164, 102]);
        assert_eq!(rgba[3], [160, 160, 164, 102]);
        // Each pixel equals its LUT entry exactly (no interpolation).
        for (px, &level) in rgba.iter().zip(mask.iter()) {
            assert_eq!(*px, lut[level as usize]);
        }
    }

    #[test]
    fn set_mask_colors_and_transparency_feed_the_lut() {
        // The widget setters flow into the LUT the overlay is built from.
        let mut w = MaskToolsWidget::new(2, 2);
        // Level 3 -> red (silx setMaskColors(rgb, 3)).
        w.set_mask_colors([255, 0, 0], Some(3));
        let lut = w.colors.lut(w.color, 1, 0.8);
        assert_eq!(&lut[3][0..3], &[255, 0, 0]);
        assert_eq!(&lut[4][0..3], &[160, 160, 164]);

        // set_transparency clamps and marks the alpha used for the selected level.
        w.set_transparency(2.0);
        assert_eq!(w.alpha, 1.0);

        // set_mask_colors(None) sets every level (silx _overlayColors[:] = rgb).
        w.set_mask_colors([0, 0, 255], None);
        let lut = w.colors.lut(w.color, 1, 0.8);
        assert!(lut[1..].iter().all(|c| c[0..3] == [0, 0, 255]));

        // reset_mask_colors puts every level back on the base color.
        w.reset_mask_colors();
        let lut = w.colors.lut(w.color, 1, 0.8);
        assert!(lut[1..].iter().all(|c| c[0..3] == [160, 160, 164]));
    }

    #[test]
    fn current_mask_color_reports_override_then_falls_back_to_base() {
        // silx getCurrentMaskColor (_BaseMaskToolsWidget.py:973-982): the
        // current level's override if set, else the base overlay color. This is
        // what the toolbar swatch reads/writes for the per-level color UI.
        let mut w = MaskToolsWidget::new(2, 2);
        w.level = 4;
        // No override yet -> base color (the default gray).
        assert_eq!(w.current_mask_color(), w.color);

        // Set this level's override -> the swatch reflects it.
        w.set_mask_colors([255, 0, 0], Some(4));
        assert_eq!(w.current_mask_color(), Color32::from_rgb(255, 0, 0));

        // A different level is unaffected and still shows the base color.
        w.level = 5;
        assert_eq!(w.current_mask_color(), w.color);

        // Resetting drops level 4 back to the base color.
        w.level = 4;
        w.reset_mask_colors();
        assert_eq!(w.current_mask_color(), w.color);
    }

    #[test]
    fn changing_the_level_makes_the_uploaded_overlay_stale() {
        // silx `levelSpinBox.valueChanged` -> `_updateColors` rebuilds the LUT
        // so the newly selected level is the highlighted (full alpha) one.
        let mut w = MaskToolsWidget::new(2, 2);
        assert!(w.overlay_stale());
        w.mark_uploaded();
        assert!(!w.overlay_stale());
        w.level = 2;
        assert!(w.overlay_stale());
        w.mark_uploaded();
        assert!(!w.overlay_stale());
    }

    #[test]
    fn overlay_z_value_is_one_above_active_image() {
        // silx MaskToolsWidget.py:482 `z = activeImage.getZValue() + 1`: the
        // overlay sits one layer above the active image, whatever its z. This
        // exercises the actual helper `apply` calls (so a regression in the
        // `+1` or the no-active fallback is caught). The `apply` -> set_item_z
        // wiring is GPU-bound (Plot2D needs a RenderState/device) and so the
        // on-screen layering itself stays UNVERIFIED.
        assert_eq!(overlay_z_value(Some(3.0)), 4.0);
        assert_eq!(overlay_z_value(Some(-2.5)), -1.5);
        // No active image -> silx default _z = 1 (MaskToolsWidget.py:285).
        assert_eq!(overlay_z_value(None), 1.0);
    }

    // ── exclusive/single mode, selection mask, events, enabled ──────────────

    #[test]
    fn single_mode_binarizes_the_selection_mask_and_exclusive_keeps_levels() {
        let mut w = MaskToolsWidget::new(2, 2);
        assert_eq!(w.multiple_masks(), MultipleMasks::Exclusive);
        assert_eq!(
            w.set_selection_mask(Some(&[0, 3, 0, 7]), 2, 2),
            Some((2, 2))
        );
        assert_eq!(w.selection_mask(), &[0, 3, 0, 7]);
        w.level = 9;
        w.set_multiple_masks(MultipleMasks::Single);
        // silx `setMultipleMasks` only hides the level widget; the level is kept.
        assert_eq!(w.level, 9);
        w.set_selection_mask(Some(&[0, 3, 0, 7]), 2, 2);
        assert_eq!(w.selection_mask(), &[0, 1, 0, 1]);
    }

    #[test]
    fn set_selection_mask_crops_pads_and_none_resets() {
        let mut w = MaskToolsWidget::new(3, 2);
        // 2x2 mask into a 3x2 (w x h) image: padded, shape is the image's.
        assert_eq!(
            w.set_selection_mask(Some(&[1, 1, 1, 1]), 2, 2),
            Some((2, 3))
        );
        assert_eq!(w.selection_mask(), &[1, 1, 0, 1, 1, 0]);
        // A wrongly sized buffer is rejected.
        assert_eq!(w.set_selection_mask(Some(&[1, 1, 1]), 2, 2), None);
        assert_eq!(w.set_selection_mask(None, 0, 0), Some((2, 3)));
        assert!(w.selection_mask().iter().all(|&c| c == 0));
    }

    #[test]
    fn mask_events_report_changes_saves_and_loads() {
        let mut w = MaskToolsWidget::new(2, 2);
        w.drain_events();
        w.update_points(1, &[0], &[0], true);
        assert_eq!(w.drain_events(), vec![MaskEvent::Changed]);
        assert!(w.drain_events().is_empty());

        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_mask_events_{}.npy", std::process::id()));
        w.save_npy(&path).unwrap();
        w.load_npy(&path).unwrap();
        let events = w.drain_events();
        let _ = std::fs::remove_file(&path);
        assert!(events.contains(&MaskEvent::Saved(path.clone())));
        assert!(events.contains(&MaskEvent::Loaded(path)));
    }

    fn npy_bytes(height: u32, width: u32, data: &[u8]) -> Vec<u8> {
        crate::render::save::encode_mask_npy(height, width, data)
    }

    #[test]
    fn loading_in_single_mode_keeps_only_masked_or_not() {
        // silx `load` goes through `setSelectionMask`, which turns the mask
        // into `mask != 0` in 'single' mode.
        let mut w = MaskToolsWidget::new(2, 2);
        w.set_multiple_masks(MultipleMasks::Single);
        w.read_npy(&npy_bytes(2, 2, &[0, 5, 255, 0])[..]).unwrap();
        assert_eq!(w.selection_mask(), &[0, 1, 1, 0]);
    }

    #[test]
    fn loading_the_current_mask_changes_nothing() {
        // silx `setSelectionMask`: "if mask has not changed, do nothing".
        let mut w = MaskToolsWidget::new(2, 2);
        w.update_points(1, &[0], &[0], true);
        w.commit();
        w.drain_events();
        w.read_npy(&npy_bytes(2, 2, &[1, 0, 0, 0])[..]).unwrap();
        assert!(w.drain_events().is_empty());
        w.undo();
        assert_eq!(w.selection_mask(), &[0, 0, 0, 0]);
    }

    #[test]
    fn loading_a_resized_mask_does_not_signal_loaded() {
        // silx `load` raises RuntimeWarning for a resized mask before it
        // reaches `sigMaskLoaded.emit`.
        let mut w = MaskToolsWidget::new(2, 2);
        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_mask_resized_{}.npy", std::process::id()));
        std::fs::write(&path, npy_bytes(1, 3, &[1, 1, 1])).unwrap();
        w.drain_events();
        let resized = w.load_npy(&path).unwrap();
        let events = w.drain_events();
        let _ = std::fs::remove_file(&path);
        assert!(resized.is_some());
        assert_eq!(w.selection_mask(), &[1, 1, 0, 0]);
        assert!(!events.contains(&MaskEvent::Loaded(path)));
    }

    #[test]
    fn overlay_only_changes_emit_no_mask_changed() {
        let mut w = MaskToolsWidget::new(2, 2);
        w.drain_events();
        w.set_transparency(0.5);
        w.set_placement((1.0, 1.0), (2.0, 2.0));
        assert!(w.drain_events().is_empty());
    }

    #[test]
    fn disabling_drops_the_tool_and_remembers_the_mask_directory() {
        let mut w = MaskToolsWidget::new(2, 2);
        w.active_tool = MaskTool::Pencil;
        assert!(w.is_enabled());
        w.set_enabled(false);
        assert!(!w.is_enabled());
        assert_eq!(w.active_tool, MaskTool::None);
        w.set_mask_file_directory(Some(std::env::temp_dir()));
        assert_eq!(w.mask_file_directory(), std::env::temp_dir());
    }

    #[test]
    fn pencil_paints_from_the_press_without_a_drag_threshold() {
        let button = |pos: egui::Pos2, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let p = |x: f32| egui::pos2(x, 5.0);
        const AREA: egui::Rect =
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(50.0, 50.0));
        let events = [
            button(p(10.0), true),
            egui::Event::PointerMoved(p(11.0)),
            button(p(11.0), false),
        ];
        let mut active = false;
        // The press itself paints; a 1 px move paints; the release finishes.
        assert_eq!(
            pencil_steps(&events, &mut active, AREA, |_| true),
            vec![(p(10.0), false), (p(11.0), false), (p(11.0), true)]
        );
        assert!(!active);
        // A press off the plot, and a move with no stroke, paint nothing.
        let events = [button(p(10.0), true), egui::Event::PointerMoved(p(11.0))];
        assert!(pencil_steps(&events, &mut active, AREA, |_| false).is_empty());
        // A stroke carried over from the previous frame continues.
        let mut active = true;
        assert_eq!(
            pencil_steps(
                &[egui::Event::PointerMoved(p(3.0))],
                &mut active,
                AREA,
                |_| false
            ),
            vec![(p(3.0), false)]
        );
    }

    /// silx `onMouseMove` hands the interaction the pointer clamped to the plot
    /// area while a button is held, and a press outside the area is not
    /// delivered at all.
    #[test]
    fn pencil_stroke_follows_the_pointer_clamped_to_the_data_area() {
        let button = |pos: egui::Pos2, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let area = egui::Rect::from_min_max(egui::pos2(10.0, 10.0), egui::pos2(50.0, 50.0));
        let mut active = false;
        let events = [
            button(egui::pos2(5.0, 30.0), true),
            button(egui::pos2(20.0, 30.0), true),
            egui::Event::PointerMoved(egui::pos2(80.0, -4.0)),
            button(egui::pos2(-9.0, 70.0), false),
        ];
        assert_eq!(
            pencil_steps(&events, &mut active, area, |_| true),
            vec![
                (egui::pos2(20.0, 30.0), false),
                (egui::pos2(50.0, 10.0), false),
                (egui::pos2(10.0, 50.0), true),
            ]
        );
        // The preview follows the same clamp during a stroke, and is absent
        // outside the area when idle (silx `Idle.onLeave` cancels it).
        let out = Some(egui::pos2(80.0, 30.0));
        assert_eq!(
            pencil_preview_cursor(out, area, true),
            Some(egui::pos2(50.0, 30.0))
        );
        assert_eq!(pencil_preview_cursor(out, area, false), None);
        assert_eq!(
            pencil_preview_cursor(Some(egui::pos2(20.0, 20.0)), area, false),
            Some(egui::pos2(20.0, 20.0))
        );
        assert_eq!(pencil_preview_cursor(None, area, true), None);
    }
}

#[cfg(test)]
pub(crate) mod panel_hint_tests {
    use super::*;
    use crate::test_util::HeadlessRun;
    use egui_kittest::Harness;

    /// Puts Noto Sans, silx's font in the Qt probes, first in `ctx`'s
    /// proportional family.
    pub(crate) fn with_noto(ctx: &egui::Context) {
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "noto".into(),
            egui::FontData::from_static(crate::test_util::NOTO_SANS).into(),
        );
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        ctx.set_fonts(defs);
    }

    pub(crate) fn set_body_pt(ctx: &egui::Context, pt: f32) {
        ctx.all_styles_mut(|s| {
            s.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::proportional(pt * 96.0 / 72.0),
            );
        });
    }

    /// qtgeom mask_tools.txt (Noto Sans 9 pt, frame top 19): the four group
    /// boxes' hints (Mask, Draw tools, Threshold, Other tools) and the panel's
    /// `hint=230x443` follow from rows.
    #[test]
    fn the_panel_hint_is_the_group_boxes_with_spacing_and_margins() {
        assert_eq!(
            group_box_hint_height(
                19.0,
                &[
                    TOOL_ROW,
                    crate::widget::form::spin_box_height(17.0),
                    DISPLAY_ROWS
                ]
            ),
            142.0
        );
        assert_eq!(group_box_hint_height(19.0, &[TOOL_ROW]), 67.0);
        assert_eq!(
            group_box_hint_height(19.0, &[TOOL_ROW, PUSH_ROW, PUSH_ROW]),
            129.0
        );
        assert_eq!(group_box_hint_height(19.0, &[PUSH_ROW]), 69.0);
        let ctx = egui::Context::default();
        with_noto(&ctx);
        set_body_pt(&ctx, 9.0);
        let mut hint = egui::Vec2::ZERO;
        for _ in 0..2 {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| hint = panel_hint(ui));
        }
        assert_eq!(hint, egui::vec2(230.0, 443.0));
    }

    /// egui's own widgets in the panel draw at the whole ppem too: the "Mask
    /// level:" caption is an egui `Label`, here in a 12.5 px host Body.
    #[test]
    fn egui_labels_in_the_panel_draw_at_the_whole_ppem() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let host = egui::FontId::proportional(12.5);
        ctx.all_styles_mut(|s| {
            s.text_styles.insert(egui::TextStyle::Body, host.clone());
        });
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(egui::RawInput::default(), |ui| {
                MaskPanel::show(ui, |p| p.group_box("Mask", |ui| level_row(ui, &mut 1)));
            });
        }
        let drawn = crate::widget::qt_font_metrics::text_font(&ctx, &host);
        assert_ne!(drawn.size, host.size, "Body must be a fractional ppem here");
        let sizes = crate::widget::qt_font_metrics::drawn_text_sizes(&out);
        let caption: Vec<_> = sizes.iter().filter(|(t, _)| t == "Mask level:").collect();
        assert_eq!(caption, [&("Mask level:".to_owned(), drawn.size)]);
    }

    /// Qt draws a group box title at the whole ppem its frame top is measured
    /// at: an 11 pt (14.67 px) Body draws at
    /// [`crate::widget::qt_font_metrics::text_font`]'s size.
    #[test]
    fn the_group_box_title_draws_at_the_whole_ppem() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        set_body_pt(&ctx, 11.0);
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(egui::RawInput::default(), |ui| {
                MaskPanel::show(ui, |p| p.group_box("Mask", |_| {}));
            });
        }
        let body = egui::TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
        let drawn = crate::widget::qt_font_metrics::text_font(&ctx, &body);
        assert_ne!(drawn.size, body.size, "Body must be a fractional ppem here");
        let sizes: Vec<(String, f32)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(
                    t.galley
                        .job
                        .sections
                        .iter()
                        .map(|s| (t.galley.text().to_owned(), s.format.font_id.size))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(sizes, [("Mask".to_owned(), drawn.size)]);
    }

    /// Each rendered group box is its hint, and the panel puts its 6 px after
    /// each whatever the host's item spacing (20 here).
    #[test]
    fn rendered_group_boxes_follow_their_rows() {
        let out = std::rc::Rc::new(std::cell::Cell::new([0.0f32; 4]));
        let o = out.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(300.0, 600.0))
            .build_ui(move |ui| {
                ui.spacing_mut().item_spacing.y = 20.0;
                let mut w = MaskToolsWidget::new(4, 4);
                MaskPanel::show(ui, |p| {
                    let y0 = p.0.cursor().min.y;
                    p.group_box("Mask", |ui| {
                        w.show_mask_actions(ui);
                        level_row(ui, &mut w.level);
                        let mut alpha = w.alpha;
                        display_rows(ui, &mut alpha);
                    });
                    let y1 = p.0.cursor().min.y;
                    p.group_box("Draw tools", |ui| {
                        draw_tool_rows(ui, &mut w.active_tool, &mut w.mask_state, true);
                    });
                    let y2 = p.0.cursor().min.y;
                    w.show_threshold_group(p, &[], false, None);
                    let y3 = p.0.cursor().min.y;
                    p.group_box("Other tools", |ui| {
                        column_push_button(ui, "Mask not finite values", false, "");
                    });
                    let y4 = p.0.cursor().min.y;
                    o.set([y1 - y0, y2 - y1, y3 - y2, y4 - y3]);
                });
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        assert_eq!(out.get(), [142.0, 67.0, 129.0, 69.0].map(|hint| hint + 6.0));
    }

    /// silx's `transparencySlider` and `pencilSlider` are Fusion `QSlider`s,
    /// 15 px high (Qt probe at window 239, and silx's mask dock): the groove
    /// is 5 rows of 171, 210, 217, 224, 171 right of the handle and 6 rows
    /// filled with the highlight left of it.
    #[test]
    fn the_display_and_pencil_sliders_are_fusion_qsliders() {
        use egui_kittest::kittest::Queryable;
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                ui.set_width(200.0);
                let mut alpha = 0.8;
                display_rows(ui, &mut alpha);
                let mut size = 25;
                pencil_rows(ui, &mut size);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let img = h.render().expect("headless wgpu render");
        let sliders: Vec<egui::Rect> = h
            .get_all_by_role(egui::accesskit::Role::Slider)
            .map(|n| n.rect())
            .collect();
        assert_eq!(sliders.len(), 2);
        let column = |r: &egui::Rect, x: f32| -> Vec<[u8; 3]> {
            (r.min.y as u32..r.max.y as u32)
                .map(|y| {
                    let p = img.get_pixel(x as u32, y).0;
                    [p[0], p[1], p[2]]
                })
                .filter(|p| p != &[239; 3])
                .collect()
        };
        for r in &sliders {
            assert_eq!(r.height(), 15.0, "{r:?}");
            let unfilled: Vec<u8> = column(r, r.max.x - 5.0).iter().map(|p| p[0]).collect();
            assert_eq!(unfilled, [171, 210, 217, 224, 171], "{r:?}");
            let filled = column(r, r.min.x + 5.0);
            assert_eq!(filled.len(), 6, "{filled:?}");
            assert_eq!(filled[3], [69, 169, 232], "{filled:?}");
        }
    }

    /// `QLabel::sizeHint` is `QFontMetrics::boundingRect`'s aligned rect, its
    /// float advance rounded up (`qlabel.cpp:609`, `qfontmetrics.cpp:746`):
    /// offscreen at Noto 9 pt "Display:" advances 44.08 px and its label is
    /// 45 px, so silx's slider starts 51 px into a 188 px row, 137 px long.
    #[test]
    fn the_display_slider_starts_after_the_rounded_up_caption() {
        use egui_kittest::kittest::Queryable;
        let origin = std::rc::Rc::new(std::cell::Cell::new(egui::Pos2::ZERO));
        let o = origin.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .build_ui(move |ui| {
                ui.set_width(188.0);
                o.set(ui.cursor().min);
                let mut alpha = 0.8;
                display_rows(ui, &mut alpha);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let origin = origin.get();
        let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
        assert_eq!(
            (slider.min.x - origin.x, slider.max.x - origin.x),
            (51.0, 188.0),
            "{slider:?}"
        );
    }

    /// silx `_createPencilSettings`' `QGridLayout` at Noto 9 pt: Qt's 9 px
    /// child margins, "Pencil size:" in column 0, and the slider in column 1
    /// under the 26 px spin box, 6 px below it and out to the grid's right edge.
    #[test]
    fn the_pencil_slider_sits_under_the_spin_box_out_to_the_grids_right_edge() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let origin = std::rc::Rc::new(std::cell::Cell::new(egui::Pos2::ZERO));
        let o = origin.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .build_ui(move |ui| {
                ui.set_width(200.0);
                o.set(ui.cursor().min);
                let mut size = 25;
                pencil_rows(ui, &mut size);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let origin = origin.get();
        let caption = h.get_by_role(Role::Label).rect();
        let slider = h.get_by_role(Role::Slider).rect();
        assert_eq!(caption.min.x - origin.x, 9.0, "{caption:?}");
        let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
        let column =
            9.0 + crate::widget::qt_font_metrics::text_width(&h.ctx, &font, "Pencil size:") + 6.0;
        assert_eq!(
            (
                slider.min.x - origin.x,
                slider.max.x - origin.x,
                slider.min.y - origin.y
            ),
            (column, 200.0 - 9.0, 9.0 + 26.0 + 6.0),
            "{slider:?}"
        );
    }

    /// silx's pencil `QSpinBox` (Minimum policy, hint 55) fills grid column 1
    /// as the slider under it does: offscreen at Noto 9 pt both are 59 px wide
    /// at x=76 in a 144 px grid, and 71 px in a 156 px one. Its step arrows
    /// sit 1 px inside its right edge, so they end 1 px short of the slider's.
    #[test]
    fn the_pencil_spin_box_fills_grid_column_1() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .build_ui(|ui| {
                ui.set_width(200.0);
                pencil_rows(ui, &mut 25);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let slider = h.get_by_role(Role::Slider).rect();
        let up = h.get_by_label("Increase pencil size").rect();
        assert_eq!(
            up.max.x,
            slider.max.x - 1.0,
            "arrows {up:?} slider {slider:?}"
        );
    }

    /// Fusion's `QGroupBox` (qtgeom: box x=779 w=212, its rows x=791 w=188)
    /// keeps its rows 12 px in from the box on both sides, and draws its frame
    /// from 1 px in on the left to the box's last column.
    #[test]
    fn a_group_box_insets_its_rows_by_12_and_its_frame_by_1_on_the_left() {
        let out = std::rc::Rc::new(std::cell::Cell::new([egui::Rect::NOTHING; 2]));
        let o = out.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                MaskPanel::show(ui, |p| {
                    let outer = p.0.available_rect_before_wrap();
                    p.group_box("Mask", |ui| {
                        ui.add_space(TOOL_ROW);
                        o.set([outer, ui.max_rect()]);
                    });
                });
            });
        h.run();
        let [outer, rows] = out.get();
        assert_eq!(
            (rows.min.x - outer.min.x, outer.max.x - rows.max.x),
            (12.0, 12.0)
        );
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let px = |x: f32| -> i32 {
            let i = (((rows.min.y + 5.0) as u32 * w + x as u32) * 4) as usize;
            let a = i32::from(raw[i + 3]);
            (i32::from(raw[i]) * a + 239 * (255 - a)) / 255
        };
        let (left, right) = (outer.min.x, outer.max.x - 1.0);
        assert_eq!(
            [px(left), px(left + 1.0), px(right), px(right + 1.0)],
            [239, 215, 215, 239]
        );
    }

    /// Fusion's group-box frame as silx's capture shows it on `SC_GroupBoxFrame`
    /// (window 239): a rounded 215 outline 1 px in from the left and top and on
    /// the right and bottom edges, a lighter line inside it, and a 236 fill.
    #[test]
    fn a_group_box_paints_fusions_frame_pixels() {
        const TL: [[i32; 8]; 8] = [
            [239, 239, 239, 239, 239, 239, 239, 239],
            [239, 229, 209, 212, 215, 215, 215, 215],
            [239, 208, 221, 230, 231, 232, 232, 232],
            [239, 212, 231, 236, 236, 236, 236, 236],
            [239, 215, 231, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
        ];
        const TR: [[i32; 8]; 8] = [
            [239, 239, 239, 239, 239, 239, 239, 239],
            [215, 215, 215, 215, 215, 212, 209, 229],
            [232, 232, 232, 232, 231, 230, 222, 208],
            [236, 236, 236, 236, 236, 236, 231, 212],
            [236, 236, 236, 236, 236, 236, 231, 215],
            [236, 236, 236, 236, 236, 236, 232, 215],
            [236, 236, 236, 236, 236, 236, 233, 215],
            [236, 236, 236, 236, 236, 236, 233, 215],
        ];
        const BL: [[i32; 8]; 8] = [
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 232, 236, 236, 236, 236, 236],
            [239, 215, 231, 236, 236, 236, 236, 236],
            [239, 212, 231, 236, 236, 236, 236, 236],
            [239, 208, 222, 230, 231, 232, 233, 233],
            [239, 229, 209, 212, 215, 215, 215, 215],
        ];
        const BR: [[i32; 8]; 8] = [
            [236, 236, 236, 236, 236, 236, 233, 215],
            [236, 236, 236, 236, 236, 236, 233, 215],
            [236, 236, 236, 236, 236, 236, 232, 215],
            [236, 236, 236, 236, 236, 236, 232, 215],
            [236, 236, 236, 236, 236, 236, 231, 215],
            [236, 236, 236, 236, 236, 236, 231, 212],
            [233, 233, 232, 232, 231, 230, 221, 208],
            [215, 215, 215, 215, 215, 212, 209, 229],
        ];
        let out = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let o = out.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(260.0, 200.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                MaskPanel::show(ui, |p| {
                    let top = p.0.cursor().min.y + group_box_frame_top(p.0, false);
                    let (left, right) = (p.0.max_rect().min.x, p.0.max_rect().max.x);
                    p.group_box("Mask", |ui| ui.add_space(TOOL_ROW));
                    let bottom = p.0.min_rect().max.y;
                    o.set(egui::Rect::from_x_y_ranges(left..=right, top..=bottom));
                });
            });
        h.run();
        let frame = out.get();
        let img = h.render().expect("headless wgpu render");
        let px = |x: f32, y: f32| -> i32 {
            let p = img.get_pixel(x as u32, y as u32).0;
            let a = i32::from(p[3]);
            (i32::from(p[0]) * a + 239 * (255 - a)) / 255
        };
        let block = |x0: f32, y0: f32| -> [[i32; 8]; 8] {
            std::array::from_fn(|r| std::array::from_fn(|c| px(x0 + c as f32, y0 + r as f32)))
        };
        let (x1, y1) = (frame.max.x - 8.0, frame.max.y - 8.0);
        assert_eq!(block(frame.min.x, frame.min.y), TL, "top left");
        assert_eq!(block(x1, frame.min.y), TR, "top right");
        assert_eq!(block(frame.min.x, y1), BL, "bottom left");
        assert_eq!(block(x1, y1), BR, "bottom right");
        let (cx, cy) = (frame.center().x.round(), frame.center().y.round());
        let col = |x: f32| -> [i32; 4] { std::array::from_fn(|k| px(x + k as f32, cy)) };
        let row = |y: f32| -> [i32; 4] { std::array::from_fn(|k| px(cx, y + k as f32)) };
        assert_eq!(row(frame.min.y), [239, 215, 232, 236], "top edge");
        assert_eq!(col(frame.min.x), [239, 215, 232, 236], "left edge");
        assert_eq!(col(frame.max.x - 4.0), [236, 236, 233, 215], "right edge");
        assert_eq!(row(frame.max.y - 4.0), [236, 236, 233, 215], "bottom edge");
    }

    /// Fusion's `SC_GroupBoxFrame` starts at the font's `QFontMetrics::height`
    /// plus 2 (Qt probe, Noto Sans at 7, 9, 11 and 14 pt: heights 13, 17, 20,
    /// 26, frames at 15, 19, 22, 28), its contents 4 px lower, and silx's rows
    /// a layout margin of 9 below that.
    #[test]
    fn a_group_box_starts_its_rows_below_the_fonts_frame_top() {
        let ctx = egui::Context::default();
        with_noto(&ctx);
        for (pt, frame) in [(7.0, 15.0), (9.0, 19.0), (11.0, 22.0), (14.0, 28.0)] {
            set_body_pt(&ctx, pt);
            let mut rows = [0.0f32; 2];
            for _ in 0..2 {
                let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                    MaskPanel::show(ui, |p| {
                        let top = p.0.cursor().min.y;
                        p.group_box("Mask", |ui| {
                            rows = [top, ui.max_rect().min.y];
                            ui.add_space(TOOL_ROW);
                        });
                    });
                });
            }
            assert_eq!(rows[1] - rows[0], frame + 4.0 + 9.0, "{pt} pt");
        }
    }

    /// The public `show_toolbar` lays its group boxes out in the panel's own
    /// layout: with the host's item spacing at 20 the Mask title still sits
    /// 9 + 1 px below the host's top (Fusion's `SC_GroupBoxLabel` y), and Draw tools the Mask box's 142 px
    /// (Noto Sans 9 pt) plus the layout's 6 px below it.
    #[test]
    fn show_toolbar_keeps_qts_group_spacing_under_any_host_spacing() {
        use egui_kittest::kittest::Queryable;
        let top = std::rc::Rc::new(std::cell::Cell::new(0.0f32));
        let t = top.clone();
        let mut w = MaskToolsWidget::new(4, 4);
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(300.0, 600.0))
            .build_ui(move |ui| {
                ui.spacing_mut().item_spacing.y = 20.0;
                t.set(ui.cursor().min.y);
                w.show_toolbar(ui);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let mask = h.get_by_label("Mask").rect();
        let draw = h.get_by_label("Draw tools").rect();
        assert_eq!(mask.min.y - top.get(), 9.0 + 1.0);
        assert_eq!(draw.min.y - mask.min.y, 142.0 + 6.0);
    }
}
