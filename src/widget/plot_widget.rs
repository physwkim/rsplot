//! The stateless egui plot view.
//!
//! Lays out the chrome gutters, applies pointer interaction to the plot limits,
//! clears the data area, draws the image and curve via wgpu paint callbacks,
//! then draws the axes and (optional) colorbar with egui's painter. The wgpu
//! layer and the chrome share one [`crate::core::transform::Transform`] derived
//! from the (possibly just-updated) limits, so they stay aligned while panning
//! and zooming (`doc/design.md` §4·§8·§11.6).
//!
//! Mouse mapping follows the active interaction mode: select mode uses primary
//! drag for ROI handles, zoom mode uses primary drag for box zoom, pan mode uses
//! primary drag for panning. Middle drag pans in every mode, as in silx
//! (`ItemsInteraction`'s `dragButtons=(LEFT_BTN, MIDDLE_BTN)`). Secondary drag
//! also pans — a recorded deviation, since silx reserves the right button for
//! click/context — and a secondary *click* opens a zoom context menu (Zoom Back
//! / Reset Zoom). Wheel zoom remains available, with Alt/Shift selecting the
//! X/Y axis.

use egui::{Pos2, Rect, Sense, Stroke, Ui};

use crate::core::marker::Marker;
use crate::core::plot::{EnabledAxes, Plot, RoiRemoval};
use crate::core::roi::{ManagedRoi, Roi, RoiInteractionMode};
use crate::core::transform::{Scale, Transform};
use crate::widget::colorbar::ColorBarWidget;
use crate::widget::interaction::{OverlayHit, RoiDrawKind, RoiGrab};

fn is_range(roi: &Roi) -> bool {
    matches!(roi, Roi::HRange { .. } | Roi::VRange { .. })
}

/// An ROI edit drag.
///
/// `grab` is what the drag grabbed on the ROI at `roi`: a specific
/// [`RoiEdge`](crate::core::roi::RoiEdge) handle ([`RoiGrab::Edge`]), applied via
/// [`Roi::move_edge`](crate::core::roi::Roi::move_edge), or the whole body
/// ([`RoiGrab::Translate`]), applied via
/// [`Roi::translate`](crate::core::roi::Roi::translate). For a translate, the
/// data position at the *previous* frame is carried in `last_data` so each
/// frame's delta is `cursor_data - last_data`.
///
/// `roi` is the ROI's [`DrawSeq`](crate::core::shape::DrawSeq) stamp: removing
/// a ROI shifts the indices, so each step looks the index up again and the drag
/// ends when its ROI is gone.
#[derive(Clone, Copy)]
struct RoiDrag {
    roi: u64,
    grab: RoiGrab,
    /// Data position last frame, used to compute the per-frame translate delta.
    /// Unused for [`RoiGrab::Edge`] (which moves to the absolute cursor).
    last_data: (f64, f64),
    /// An arc's control points when the drag began; `None` for other ROIs.
    arc_press: Option<interaction::ArcControlPoints>,
}

/// A drag in progress on a plot, one per button, stashed in egui temp memory
/// from the frame it starts to the release of `button`.
#[derive(Clone, Copy)]
struct PointerDrag {
    button: interaction::MouseButton,
    owner: DragOwner,
}

/// What a drag moves; only [`drag_owner`] chooses it.
#[derive(Clone, Copy)]
enum DragOwner {
    /// A draggable marker, by its stable handle: the index into `plot.markers`
    /// (the z-sorted mirror rebuilt each frame) is re-resolved every step.
    Marker(crate::core::backend::ItemHandle),
    Roi(RoiDrag),
    /// A draggable non-marker item (silx `DraggableMixIn`, e.g. `ImageBase`)
    /// and the previous pointer position in data coordinates.
    Item {
        handle: crate::core::backend::ItemHandle,
        last: (f64, f64),
    },
    /// The zoom rectangle from its press position.
    BoxZoom {
        start: Pos2,
    },
    /// The view follows the pointer from `last`, its previous pixel position.
    Pan {
        last: Pos2,
    },
}

/// One drag step of a draggable item (silx `item.drag(from_, to)`): the item
/// moves by `to - from` in data coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemDragStep {
    /// The dragged item.
    pub handle: crate::core::backend::ItemHandle,
    /// Previous pointer position, data coordinates.
    pub from: (f64, f64),
    /// Current pointer position, data coordinates.
    pub to: (f64, f64),
}

/// What `apply_interaction` produced this frame.
struct Interaction {
    /// This frame's drag step of a draggable item, or `None`.
    item_drag: Option<ItemDragStep>,
    /// In-progress box-zoom selection rectangle (screen space).
    selection: Option<egui::Rect>,
    /// silx's extra "zoomedArea" outline while an axis is disabled for zoom or
    /// the aspect is kept (screen space).
    zoomed_area: Option<egui::Rect>,
    /// Index of the ROI whose bounds an edge drag or whole-ROI translate changed
    /// this frame.
    roi_changed: Option<usize>,
    /// Index of the ROI whose edit drag started this frame.
    roi_editing_started: Option<usize>,
    /// Index of the ROI whose edit drag ended this frame (its release).
    roi_editing_finished: Option<usize>,
    /// Index in `plot.rois` of an ROI just created this frame by a finished
    /// on-plot draw (silx `RegionOfInterestManager` shape-finished), or `None`.
    roi_created: Option<usize>,
    /// See [`PlotResponse::roi_creation_started`].
    roi_creation_started: Option<usize>,
    /// The ROI-creation session ended this frame (silx `quit()`); see
    /// [`RoiLimits`].
    roi_session_finished: bool,
    /// See [`PlotResponse::roi_cancelled`].
    roi_cancelled: Option<RoiRemoval>,
    /// See [`PlotResponse::roi_displaced`].
    roi_displaced: Vec<RoiRemoval>,
    /// Index of the ROI a right-click context-menu "Remove" targeted this frame
    /// (silx `_createMenuForRoi` remove action), or `None`. The caller
    /// (`high_level.rs`) performs the removal through its owning API so the
    /// `RoiAboutToBeRemoved` event fires; the menu only signals intent.
    roi_removed: Option<usize>,
    /// Index of the ROI a click or drag made current this frame, or `None`.
    /// Applied by the caller via `set_current_roi` so the `CurrentRoiChanged`
    /// event fires.
    roi_make_current: Option<usize>,
    /// `(index, mode)` chosen this frame from a ROI's right-click interaction-mode
    /// submenu (silx `createMenuForInteractionMode`), or `None`. Applied by the
    /// caller via `set_roi_interaction_mode` so the `RoiInteractionModeChanged`
    /// event fires; the menu only signals intent.
    roi_set_interaction_mode: Option<(usize, RoiInteractionMode)>,
    /// See [`PlotResponse::menu_zoom`].
    menu_zoom: Option<MenuZoom>,
    /// See [`PlotResponse::limits_set`].
    limits_set: bool,
    /// This frame's draw-state events in `RoiCreate` mode (silx
    /// `drawingProgress` / `drawingFinished`), oldest first. Surfaced on
    /// `PlotResponse.draw_events` so `high_level.rs` can emit the
    /// corresponding `PlotEvent`s.
    draw_events: Vec<interaction::DrawEvent>,
    /// Handle of the marker a drag moved this frame (silx `markerMoving`), or
    /// `None`. Set only on the frame the marker actually moved.
    marker_moved: Option<crate::core::backend::ItemHandle>,
    /// Cursor pixel of the frame's [`Self::marker_moved`] (silx `markerMoving`
    /// `xpixel` / `ypixel`).
    marker_cursor: Option<Pos2>,
    /// Handle of the marker whose drag began this frame (silx `beginDrag` on a
    /// draggable marker), or `None`. Set on the frame the grab is anchored.
    marker_drag_started: Option<crate::core::backend::ItemHandle>,
    /// See [`PlotResponse::marker_drag_origin`].
    marker_drag_origin: Option<Pos2>,
    /// Handle of the marker whose drag ended this frame (silx `endDrag`
    /// `markerMoved`), or `None`. Set on the frame the primary button is
    /// released while a marker drag was active.
    marker_drag_finished: Option<crate::core::backend::ItemHandle>,
    /// The low-level pointer event detected over the data area this frame
    /// (click / double-click / move), or `None`.
    pointer_event: Option<interaction::PlotPointerEvent>,
}
use crate::core::plot::BaseEntry;
use crate::render::backend_wgpu::{ClearCallback, DataCallback};
use crate::widget::{chrome, detached, interaction};

/// Primary pointer behavior used by [`PlotView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlotInteractionMode {
    /// Primary clicks select items in high-level widgets; primary drags adjust
    /// ROI handles without starting a box zoom.
    Select,
    /// Primary drag pans the plot.
    Pan,
    /// Primary drag draws a box zoom. This preserves the original low-level
    /// [`PlotView::show`] behavior.
    #[default]
    Zoom,
    /// Pencil / mask-draw mode: the primary drag is reserved for painting the
    /// mask, so it must not pan, draw a box zoom, or start an ROI/box-select
    /// (silx `MaskToolsWidget` activating the plot's pencil draw interaction,
    /// `MaskToolsWidget.py:849-876`). Secondary-drag panning and wheel zoom are
    /// left intact, matching silx's draw interaction. `apply_interaction`
    /// suppresses pan (`== Pan`) and box-zoom (`== Zoom`) by mode comparison and
    /// suppresses the ROI-edge grab explicitly, so no primary-drag plot gesture
    /// fires in this mode.
    MaskDraw,
    /// On-plot ROI creation: the primary drag draws a new ROI of the given
    /// [`RoiDrawKind`] via a [`DrawState`](interaction::DrawState), mirroring
    /// silx `RegionOfInterestManager.start(roiClass)` arming a draw shape
    /// (`tools/roi.py`). Like [`MaskDraw`](Self::MaskDraw) it reserves the
    /// primary drag — it does not pan, box-zoom, or grab an ROI edge — while a
    /// finished draw appends a new ROI to `plot.rois`. Secondary-drag panning and
    /// wheel zoom stay intact. Creation re-arms continuously (draw repeatedly
    /// until the mode changes), matching silx's default continuous mode.
    RoiCreate(RoiDrawKind),
    /// silx `DrawMode`: the primary drag belongs to the caller's
    /// [`DrawState`](interaction::DrawState) alone (see
    /// [`PlotView::show_with_draw`]). Like [`MaskDraw`](Self::MaskDraw) it neither
    /// pans, box-zooms, grabs an ROI edge nor drags a marker, since silx's draw
    /// mode has no `ItemsInteraction`.
    Draw,
}

/// How an ROI-creation session ends (silx
/// `InteractiveRegionOfInterestManager.ValidationMode`, `tools/roi.py:1018-1040`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoiValidationMode {
    /// Ends once the maximum number of ROIs is reached.
    Auto,
    /// Ends when Enter is pressed (silx default).
    Enter,
    /// Ends on reaching the maximum number of ROIs or on Enter.
    AutoEnter,
    /// The user cannot end the session; the host leaves the mode itself.
    None,
}

/// ROI-creation limits (silx `setMaxRois` / `setValidationMode`,
/// `tools/roi.py:990-1070`). The plot never leaves [`PlotInteractionMode::RoiCreate`]
/// by itself: [`PlotResponse::roi_session_finished`] tells the host when silx's
/// `quit()` would have fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoiLimits {
    max_rois: Option<std::num::NonZeroUsize>,
    validation: RoiValidationMode,
}

impl Default for RoiLimits {
    /// No limit and [`RoiValidationMode::Enter`], as silx initialises.
    fn default() -> Self {
        Self {
            max_rois: None,
            validation: RoiValidationMode::Enter,
        }
    }
}

impl RoiLimits {
    /// Maximum number of ROIs, `None` for no limit (silx raises `ValueError`
    /// for a non-positive maximum, which `NonZeroUsize` rules out).
    #[must_use]
    pub fn with_max_rois(mut self, max: Option<std::num::NonZeroUsize>) -> Self {
        self.max_rois = max;
        self
    }

    #[must_use]
    pub fn with_validation_mode(mut self, mode: RoiValidationMode) -> Self {
        self.validation = mode;
        self
    }

    pub fn max_rois(&self) -> Option<std::num::NonZeroUsize> {
        self.max_rois
    }

    pub fn validation_mode(&self) -> RoiValidationMode {
        self.validation
    }

    /// The status `message` with silx's `getMessage` timeout suffix: when an
    /// `exec(timeout)` is pending, " - {n} seconds remaining" with `n` the
    /// whole remaining seconds, at least 1 (`tools/roi.py:1109-1113`).
    #[must_use]
    pub fn message_with_timeout(message: &str, remaining: Option<std::time::Duration>) -> String {
        match remaining {
            None => message.to_owned(),
            Some(r) => format!("{message} - {} seconds remaining", r.as_secs().max(1)),
        }
    }

    /// silx `isMaxRois`: the limit is set and `count` has reached it.
    pub fn is_max(&self, count: usize) -> bool {
        self.max_rois.is_some_and(|m| count >= m.get())
    }

    fn enter_ends(&self) -> bool {
        matches!(
            self.validation,
            RoiValidationMode::Enter | RoiValidationMode::AutoEnter
        )
    }

    fn auto_ends(&self, count: usize) -> bool {
        matches!(
            self.validation,
            RoiValidationMode::Auto | RoiValidationMode::AutoEnter
        ) && self.is_max(count)
    }
}

impl PlotInteractionMode {
    /// [`Self::roi_creation_message`] honouring `limits` (silx
    /// `__updateMessage`, `tools/roi.py:1156-1170`): "Select a {name}" for a
    /// maximum of 1, "Select {n}/{max} {name}s" for a larger maximum, with
    /// " - Press Enter to confirm" appended in [`RoiValidationMode::Enter`] once
    /// the maximum is reached.
    pub fn roi_creation_message_with(self, roi_count: usize, limits: RoiLimits) -> Option<String> {
        let PlotInteractionMode::RoiCreate(kind) = self else {
            return None;
        };
        let name = kind.short_name();
        let Some(max) = limits.max_rois else {
            return self.roi_creation_message(roi_count);
        };
        let max = max.get();
        let mut message = if max <= 1 {
            format!("Select a {name}")
        } else {
            format!("Select {roi_count}/{max} {name}s")
        };
        if limits.validation == RoiValidationMode::Enter && limits.is_max(roi_count) {
            message.push_str(" - Press Enter to confirm");
        }
        Some(message)
    }

    /// The silx ROI-creation status message for this mode given the current ROI
    /// count, for display in a host status bar (silx
    /// `InteractiveRegionOfInterestManager.getMessage` / `__updateMessage`,
    /// `tools/roi.py:1101-1175`). Returns `Some("Select {name}s ({n} selected)")`
    /// while a [`RoiCreate`](Self::RoiCreate) kind is armed, else `None`.
    ///
    /// rsplot models neither silx's exec/started lifecycle (creation re-arms
    /// continuously while the mode is set, so there is no "Done"/"Use ... edition
    /// mode" phase) nor a max-ROI limit or Enter-validation, so only silx's
    /// unlimited branch (`max_ is None`) is produced; the other branches have no
    /// rsplot analogue and collapse to `None`/this single message.
    pub fn roi_creation_message(self, roi_count: usize) -> Option<String> {
        match self {
            PlotInteractionMode::RoiCreate(kind) => Some(format!(
                "Select {}s ({} selected)",
                kind.short_name(),
                roi_count
            )),
            _ => None,
        }
    }
}

/// What [`PlotView::show`] returns: the egui [`Response`](egui::Response) plus
/// the display [`Transform`] used this frame. The transform lets callers map
/// pointer pixels to data coordinates and run picking
/// ([`interaction::nearest_point`](crate::nearest_point) /
/// [`image_index`](crate::image_index)) against their own data
/// (`doc/design.md` §13 C2).
pub struct PlotResponse {
    pub response: egui::Response,
    pub transform: Transform,
    /// The plot's [`Plot::data_foreground`] this frame: an unset item colour
    /// ([`crate::ItemColor`]) drawn over the plot resolves to it.
    pub data_foreground: egui::Color32,
    /// Index into `Plot::rois` of the region whose bounds changed this frame
    /// from an edge drag or whole-ROI translate, or `None` (`doc/design.md`
    /// §13 C3).
    pub roi_changed: Option<usize>,
    /// Index into `Plot::rois` of the ROI whose edit drag started this frame
    /// (silx `sigEditingStarted`), or `None`.
    pub roi_editing_started: Option<usize>,
    /// Index into `Plot::rois` of the ROI whose edit drag ended this frame
    /// (silx `sigEditingFinished`), or `None`.
    pub roi_editing_finished: Option<usize>,
    /// Index into `Plot::rois` of an ROI created this frame by a finished
    /// on-plot draw in [`PlotInteractionMode::RoiCreate`] (silx
    /// `RegionOfInterestManager` shape-finished), or `None`.
    pub roi_created: Option<usize>,
    /// Index into `Plot::rois` of the ROI whose creation started this frame (silx
    /// `sigRoiAdded` + `sigInteractiveRoiCreated`): the draw's first
    /// `drawingProgress`, or its `drawingFinished` for a single-click kind. The
    /// ROI is live from here on, following the draw until `roi_created`
    /// finalizes it.
    pub roi_creation_started: Option<usize>,
    /// The [`PlotInteractionMode::RoiCreate`] session reached its end this frame
    /// per [`RoiLimits`] (silx `quit()`): the maximum was reached in an `Auto`
    /// mode, or Enter was pressed in an `Enter` mode. The host leaves the mode.
    pub roi_session_finished: bool,
    /// The ROI still being drawn, removed this frame because its session ended:
    /// Enter, or a mode change. It was removed before any ROI this response
    /// names.
    pub roi_cancelled: Option<RoiRemoval>,
    /// The ROIs removed this frame because the one just created exceeded
    /// [`RoiLimits`]' maximum (silx `__added` "redo last one"), in removal
    /// order. The ROI indices in this response count after these removals.
    pub roi_displaced: Vec<RoiRemoval>,
    /// Index of the ROI a right-click context-menu "Remove" targeted this frame
    /// (silx `_createMenuForRoi` remove action), or `None`. `PlotWidget::show`
    /// performs the removal via [`crate::PlotWidget::remove_roi`] (emitting
    /// [`crate::PlotEvent::RoiAboutToBeRemoved`]); the menu only signals intent.
    pub roi_removed: Option<usize>,
    /// Index of the ROI a click or drag made current this frame (silx
    /// `_plotSignals`), or `None`. `PlotWidget::show` applies it via
    /// [`crate::PlotWidget::set_current_roi`] (emitting
    /// [`crate::PlotEvent::CurrentRoiChanged`]).
    pub roi_make_current: Option<usize>,
    /// `(index, mode)` chosen this frame from a ROI's right-click
    /// interaction-mode submenu (silx `createMenuForInteractionMode`), or `None`.
    /// `PlotWidget::show` applies it via [`crate::PlotWidget::set_roi_interaction_mode`]
    /// (emitting [`crate::PlotEvent::RoiInteractionModeChanged`]).
    pub roi_set_interaction_mode: Option<(usize, RoiInteractionMode)>,
    /// The zoom entry chosen this frame, under [`PlotView::with_host_zoom`].
    pub(crate) menu_zoom: Option<MenuZoom>,
    /// A gesture set the view this frame, which silx reports even when the
    /// limits come out the same.
    pub(crate) limits_set: bool,
    /// Handle of the marker an on-screen drag moved this frame (silx
    /// `markerMoving`), or `None`. The mirror `Plot::markers` is already updated
    /// for this frame's render; `PlotWidget::show` persists the change back to
    /// the backend item and emits [`crate::PlotEvent::MarkerMoved`].
    pub marker_moved: Option<crate::core::backend::ItemHandle>,
    /// Cursor pixel of this frame's [`Self::marker_moved`] (silx `markerMoving`
    /// `xpixel` / `ypixel`); set exactly when `marker_moved` is.
    pub marker_cursor: Option<Pos2>,
    /// Handle of the marker whose drag *began* this frame (silx `beginDrag` on a
    /// draggable marker), or `None`. `PlotWidget::show` emits
    /// [`crate::PlotEvent::MarkerDragStarted`]. The first
    /// [`Self::marker_moved`] fires on the same frame (the grab is also a move).
    pub marker_drag_started: Option<crate::core::backend::ItemHandle>,
    /// Where the pointer was pressed to start this frame's marker drag; set
    /// exactly when [`Self::marker_drag_started`] is. silx `beginDrag` reports a
    /// first `markerMoving` there (`PlotInteraction.py:1332`), before the marker
    /// moves, and `PlotWidget::show` does the same.
    pub marker_drag_origin: Option<Pos2>,
    /// Handle of the marker whose drag *ended* this frame (silx `endDrag`
    /// `markerMoved`), or `None`. `PlotWidget::show` emits
    /// [`crate::PlotEvent::MarkerDragFinished`]; the marker's final position is
    /// already persisted by the preceding [`Self::marker_moved`] frames.
    pub marker_drag_finished: Option<crate::core::backend::ItemHandle>,
    /// This frame's drag step of a draggable item found through
    /// [`PlotView::with_draggable_item`] (silx `ItemsInteraction.drag` calling
    /// `item.drag(from_, to)`); the caller applies `to - from` to the item.
    pub item_drag: Option<ItemDragStep>,
    /// The low-level pointer event detected over the data area this frame
    /// (silx `prepareMouseSignal` "mouseClicked" / "mouseDoubleClicked" /
    /// "mouseMoved", `PlotEvents.py:58-71`), or `None` when there was none. The
    /// data coordinates are projected through the display [`Transform`]. A
    /// click/double-click takes precedence over a bare move in the same frame.
    pub pointer_event: Option<interaction::PlotPointerEvent>,
    /// Every draw-mode event produced this frame, oldest first (silx
    /// `drawingProgress` / `drawingFinished`). Filled by
    /// [`PlotView::show_with_draw`] and, in [`PlotInteractionMode::RoiCreate`],
    /// by the ROI draw; empty on the plain [`PlotView::show`] /
    /// [`PlotView::show_with_interaction`] paths. A freehand drag's first frame
    /// carries two, as silx notifies `beginDrag` and `drag` separately.
    pub draw_events: Vec<interaction::DrawEvent>,
    /// The active primary-pointer interaction mode this frame (silx's current
    /// `Interaction.StateMachine` mode), surfaced read-only for status-bar UIs.
    pub interaction_mode: PlotInteractionMode,
    /// New colormap `(vmin, vmax)` when an interactive colorbar handle was dragged
    /// this frame (only when [`Plot::colorbar_interactive`] is set), else `None`.
    /// The caller applies it to the colormap and re-uploads the image — the same
    /// single-owner pattern as [`Self::marker_moved`]. The colorbar handles
    /// already paint at the dragged level, so there is no visual lag.
    pub colorbar_dragged_levels: Option<(f64, f64)>,
    /// New colormap gamma when the interactive colorbar's Gamma marker was
    /// dragged this frame, clipped to silx's spin-box `[0.01, 100]`; applied by
    /// the caller like [`Self::colorbar_dragged_levels`].
    pub colorbar_dragged_gamma: Option<f64>,
}

/// What [`PlotView::show_with_draw`] returns: the [`PlotResponse`], whose
/// [`PlotResponse::draw_events`] carries the draw-mode events of this frame.
pub struct DrawResponse {
    /// The underlying plot response (egui response + display transform).
    pub plot: PlotResponse,
}

/// A zoom entry of the plot's context menu, for a host that owns the reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuZoom {
    Back,
    Reset,
}

/// The caller-supplied callbacks [`apply_interaction`] consults.
struct Hooks<'h> {
    draggable_item: Option<&'h dyn Fn(Pos2) -> Option<crate::core::backend::ItemHandle>>,
    marker_selectable: Option<&'h dyn Fn(Pos2) -> bool>,
    menu_ext: Option<&'h mut dyn FnMut(&mut Ui)>,
    item_hit: Option<&'h dyn Fn(Pos2) -> bool>,
    roi_limits: RoiLimits,
    draw_polygon: bool,
    /// Items hover, click and drag this frame.
    items: bool,
    host_zoom: bool,
}

/// Stateless view that renders a [`Plot`] into an egui `Ui`.
#[derive(Default)]
pub struct PlotView<'a> {
    /// Custom entries appended to the plot's built-in right-click menu. The
    /// plot response carries exactly ONE `Response::context_menu` registration
    /// (the built-in one in `apply_interaction`); registering a second menu on
    /// the same response makes egui close the popup the first registration
    /// just opened (the second `Popup::show` sees the menu's `Area` already
    /// shown this frame, so the opening click counts as a close-click) — no
    /// menu ever appears. Callers therefore extend the single menu through
    /// this hook instead (silx `plotContextMenu.py` likewise adds actions to
    /// the plot's default menu rather than installing a second one).
    menu_ext: Option<&'a mut dyn FnMut(&mut Ui)>,
    /// Whether a selectable item lies under a pixel (silx `_pickTopMost(x, y,
    /// isSelectable)`). A left click on one is the item's, never half of a
    /// double click. Without it no click is treated as being on an item.
    item_hit: Option<&'a dyn Fn(Pos2) -> bool>,
    /// Whether a selectable marker lies under a pixel. Over one that cannot be
    /// dragged the pointing-hand cursor shows (silx `_setCursorForMarker`).
    marker_selectable: Option<&'a dyn Fn(Pos2) -> bool>,
    /// The plot-wide cursor (silx `setGraphCursorShape`); `None` is silx's
    /// `unsetCursor`. Item hover cursors override it.
    graph_cursor: Option<interaction::CursorShape>,
    /// The topmost draggable non-marker item under a pixel (silx
    /// `_pickTopMost(x, y, isDraggable)`), e.g. a draggable image.
    draggable_item: Option<&'a dyn Fn(Pos2) -> Option<crate::core::backend::ItemHandle>>,
    /// silx `DrawSelectMode`: items keep their own interaction and a press that
    /// lands on one is not the draw's. Only used by [`Self::show_with_draw`].
    select_draw: bool,
    /// A polygon is being drawn, so the menu offers "Close the polygon": set by
    /// [`Self::show_with_draw`] for its own draw, or by
    /// [`Self::with_polygon_draw`] for a draw the caller runs.
    draw_polygon: bool,
    /// A select-draw is under way, so no item sees the pointer (silx
    /// `FocusManager.Focus`).
    draw_holds_pointer: bool,
    /// Maximum ROI count and validation mode of an ROI-creation session.
    roi_limits: RoiLimits,
    /// The menu's zoom entries are returned instead of applied to the [`Plot`].
    host_zoom: bool,
}

impl<'a> PlotView<'a> {
    /// Create a new plot view.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append custom entries to the plot's built-in right-click context menu,
    /// after the Zoom Back / Reset Zoom items. See `Self::menu_ext` for why
    /// this hook (and not a second `Response::context_menu`) is the way to add
    /// custom menu entries.
    pub fn with_context_menu(mut self, ext: &'a mut dyn FnMut(&mut Ui)) -> Self {
        self.menu_ext = Some(ext);
        self
    }

    /// Tell the view which pixels lie on a selectable item, so that a click on
    /// one is not counted towards a double click (silx `ItemsInteraction.click`).
    pub fn with_item_hit(mut self, hit: &'a dyn Fn(Pos2) -> bool) -> Self {
        self.item_hit = Some(hit);
        self
    }

    /// Tell the view which pixels lie on a selectable marker, so a marker that
    /// cannot be dragged still shows the pointing cursor (silx
    /// `_setCursorForMarker`, `PlotInteraction.py:1177-1179`).
    pub fn with_marker_selectable(mut self, hit: &'a dyn Fn(Pos2) -> bool) -> Self {
        self.marker_selectable = Some(hit);
        self
    }

    /// Set the cursor shown over the whole plot widget (silx
    /// `PlotWidget.setGraphCursorShape`); a marker or ROI hover cursor still
    /// takes precedence, as in silx where the interaction resets it per hover.
    pub fn with_graph_cursor(mut self, cursor: Option<interaction::CursorShape>) -> Self {
        self.graph_cursor = cursor;
        self
    }

    /// Tell the view which draggable item (not a marker) lies under a pixel, so a
    /// left drag starting on it moves it (silx `ItemsInteraction.beginDrag` with
    /// `DraggableMixIn`, e.g. `ImageBase`). The drag steps come back in
    /// [`PlotResponse::item_drag`]; a marker or ROI handle under the press wins.
    pub fn with_draggable_item(
        mut self,
        pick: &'a dyn Fn(Pos2) -> Option<crate::core::backend::ItemHandle>,
    ) -> Self {
        self.draggable_item = Some(pick);
        self
    }

    /// Combine item interaction with [`Self::show_with_draw`] (silx
    /// `DrawSelectMode`, `ItemsInteractionForCombo`): a left press on a draggable
    /// marker, an ROI handle or a selectable / draggable item (see
    /// [`Self::with_item_hit`], [`Self::with_marker_selectable`],
    /// [`Self::with_draggable_item`]) goes to that item and never to the draw.
    pub fn with_select_draw(mut self) -> Self {
        self.select_draw = true;
        self
    }

    /// Return the menu's zoom entries in [`PlotResponse::menu_zoom`]: a reset
    /// needs the item data, which only the host holds.
    pub(crate) fn with_host_zoom(mut self) -> Self {
        self.host_zoom = true;
        self
    }

    /// Tell the view that the caller draws a polygon on it, e.g. the mask
    /// polygon tool ([`MaskToolsWidget::draws_polygon`](crate::widget::mask_tools::MaskToolsWidget::draws_polygon)),
    /// so its menu offers "Close the polygon" (silx `contextMenuEvent`,
    /// PlotWidget.py:686-692).
    pub fn with_polygon_draw(mut self, polygon: bool) -> Self {
        self.draw_polygon = polygon;
        self
    }

    /// Limit the ROIs an [`PlotInteractionMode::RoiCreate`] session creates and
    /// choose how it ends (silx `setMaxRois` / `setValidationMode`).
    pub fn with_roi_limits(mut self, limits: RoiLimits) -> Self {
        self.roi_limits = limits;
        self
    }

    /// Render the plot with the default zoom interaction mode, filling the
    /// available space. Returns the egui response and the display transform used
    /// this frame.
    pub fn show(self, ui: &mut Ui, plot: &mut Plot) -> PlotResponse {
        self.show_with_interaction(ui, plot, PlotInteractionMode::Zoom)
    }

    /// Restore the previously stored view from the limits history, mirroring
    /// silx `ZoomBackAction` (`getLimitsHistory().pop()`). Returns `true` if a
    /// stored view was restored, `false` if the history was empty. The toolbar
    /// zoom-back button (a later wave) calls through this.
    pub fn zoom_back(&self, plot: &mut Plot) -> bool {
        plot.zoom_back()
    }

    /// Render the plot with an explicit primary-pointer interaction mode.
    pub fn show_with_interaction(
        self,
        ui: &mut Ui,
        plot: &mut Plot,
        interaction_mode: PlotInteractionMode,
    ) -> PlotResponse {
        let hooks = Hooks {
            menu_ext: self.menu_ext,
            item_hit: self.item_hit,
            marker_selectable: self.marker_selectable,
            draggable_item: self.draggable_item,
            roi_limits: self.roi_limits,
            draw_polygon: self.draw_polygon,
            items: mode_hovers_items(interaction_mode) && !self.draw_holds_pointer,
            host_zoom: self.host_zoom,
        };
        // The static colorbar is the `ColorBarWidget` itself, allocated in a
        // column beside the plot (the one ImageView lays out the same way).
        let with_colorbar = (plot.colormap.is_some() || plot.colorbar_empty) && plot.show_colorbar;
        // A colormap-less plot has no histogram to show: its bar is the empty widget.
        let interactive_bar = plot.colorbar_interactive && plot.colormap.is_some();
        let side_bar = (with_colorbar && !interactive_bar).then(|| {
            match &plot.colormap {
                Some(cmap) => ColorBarWidget::new(cmap.clone()),
                None => ColorBarWidget::empty(),
            }
            .with_settings(&plot.colorbar_settings)
        });
        let bar_w = side_bar.as_ref().map_or(0.0, ColorBarWidget::column_width);
        let avail = ui.available_size();
        let (rect, space) = ui.allocate_exact_size(
            egui::vec2((avail.x - bar_w).max(0.0), avail.y),
            Sense::hover(),
        );
        // The plot's state is keyed on its response id. The space's own id counts
        // the widgets drawn before it, a position bar shown some frames among them.
        let response = ui.interact(
            space.rect,
            egui::Id::unique(plot.id).with("plot"),
            Sense::click_and_drag(),
        );
        if let Some(bar) = &side_bar {
            let column = Rect::from_min_size(rect.right_top(), egui::vec2(bar_w, rect.height()));
            match plot.colorbar_background {
                Some(fill) => {
                    ui.painter().rect_filled(column, 0.0, fill);
                    ui.scope(|ui| {
                        ui.visuals_mut().override_text_color = Some(plot.foreground);
                        bar.show_column(ui, column);
                    });
                }
                None => {
                    bar.show_column(ui, column);
                }
            }
        }
        let mode_cancelled = cancel_on_mode_change(&response, plot, interaction_mode);
        let middle_pans = !mode_hovers_items(interaction_mode) || self.select_draw;
        ui.data_mut(|d| d.insert_temp(middle_pans_id(response.id), middle_pans));
        plot.pixels_per_point = ui.ctx().pixels_per_point();
        plot.dots_per_inch = crate::core::items::dots_per_inch(ui.ctx());
        if let Some(shape) = self.graph_cursor
            && response.hovered()
        {
            ui.ctx().set_cursor_icon(shape.to_egui());
        }

        // Chrome gutters are silx's margins, grown where an axis' tick labels
        // and title at the current limits would not fit side by side.
        let with_y2 = plot.has_right_axis();
        let axes_displayed = plot.axes_displayed();
        let chrome_request = chrome::ChromeRequest {
            colorbar: with_colorbar && interactive_bar,
            y2: with_y2,
            margins: plot.margins,
            // Hidden axes zero the margins (silx setAxesDisplayed(False)).
            axes_hidden: !axes_displayed,
            extra: plot
                .extra
                .iter()
                .map(|a| chrome::ExtraAxisChrome {
                    side: a.side,
                    label: a.label.is_some(),
                })
                .collect(),
        };
        let (chrome_layout, laid_text) = chrome::layout_clearing(rect, &chrome_request, |area| {
            chrome::axis_text(ui.painter(), plot, area)
        });
        let area = chrome_layout.data_area;

        // A resize (or any write that bypassed the setters) re-fits the stored
        // limits to the new area, as silx `resizeGL` does through `setLimits`.
        plot.fit_aspect_in(chrome::layout(rect, &chrome_request).data_area, area);
        // Map input through the transform the user currently sees, then update
        // limits; this frame re-renders with the new limits below.
        let view = plot.transform(area);
        let Interaction {
            item_drag,
            selection,
            zoomed_area,
            roi_changed,
            roi_editing_started,
            roi_editing_finished,
            roi_created,
            roi_creation_started,
            roi_session_finished,
            roi_cancelled,
            roi_displaced,
            roi_removed,
            roi_make_current,
            roi_set_interaction_mode,
            menu_zoom,
            limits_set,
            marker_moved,
            marker_cursor,
            marker_drag_started,
            marker_drag_origin,
            marker_drag_finished,
            draw_events,
            pointer_event,
        } = apply_interaction(ui, &response, plot, area, &view, interaction_mode, hooks);

        // Final transforms for this frame (after any interaction). The left
        // (main) transform drives the image, the left axes, and left-bound
        // curves; the optional right (y2) transform drives right-bound curves
        // and the right ticks.
        let transform = plot.transform(area);
        let transform_right = plot.transform_y2(area);
        let ppp = ui.ctx().pixels_per_point();
        let ortho_left = transform.ortho_matrix_f64(ppp);
        let axis_scale_left = transform.axis_scales();
        let (ortho_right, axis_scale_right) = (
            transform_right.ortho_matrix_f64(ppp),
            transform_right.axis_scales(),
        );
        // Per-extra-axis transforms (parallel to plot.extra), reused below for
        // both the curve matrices and the stacked tick chrome. An axis with no
        // range yields `None`; bound curves then fall back to the left matrix.
        let extra_transforms: Vec<Option<crate::core::transform::Transform>> =
            (0..plot.extra.len())
                .map(|i| plot.transform_extra(i, area))
                .collect();
        let mut ortho_extra = Vec::with_capacity(extra_transforms.len());
        let mut axis_scale_extra = Vec::with_capacity(extra_transforms.len());
        for t in &extra_transforms {
            match t {
                Some(t) => {
                    ortho_extra.push(t.ortho_matrix_f64(ppp));
                    axis_scale_extra.push(t.axis_scales());
                }
                None => {
                    ortho_extra.push(ortho_left);
                    axis_scale_extra.push(axis_scale_left);
                }
            }
        }

        // Data-area size in physical pixels, for the curve's pixel-space line
        // expansion (`area` is in logical points).
        let viewport_px = [area.width() * ppp, area.height() * ppp];

        let style = chrome::Style::new(plot.foreground, plot.background, plot.grid_color);

        let painter = ui.painter();
        // Chrome background (silx `setBackgroundColors`' first colour): the
        // surround behind the gutters, painted under everything else.
        painter.rect_filled(rect, egui::CornerRadius::ZERO, plot.background);
        // Data layer (wgpu), clipped to the data area: clear, image, then curve.
        painter.add(egui_wgpu::Callback::new_paint_callback(
            area,
            ClearCallback {
                color: plot.data_background,
                plot_id: plot.id,
            },
        ));
        // Grid in the frame layer: over the data background, under every item
        // (silx paints the `GLPlotFrame` grid before the item pass). Hidden with
        // the axes.
        if axes_displayed {
            chrome::draw_grid_with_x_tick_mode(
                painter,
                &transform,
                &style,
                plot.grid,
                plot.x_max_ticks,
                plot.y_max_ticks,
                plot.x_tick_mode(),
                plot.x_time_zone(),
                plot.x_time_offset(),
            );
        }
        // Decimation is opt-in (`Plot::decimate_curves`) and needs a linear
        // x-axis (equal data-x bins map to equal pixel columns); 0 disables it
        // and draws every vertex, as silx does.
        let decimate_columns = if plot.decimate_curves && transform.x.scale == Scale::Linear {
            viewport_px[0].ceil() as u32
        } else {
            0
        };
        // Base layer (silx `_renderItems(overlay=False)`): images, curves,
        // triangles and non-overlay shapes/lines in one back-to-front list by
        // z, then insertion order, all under the frame. Consecutive GPU items
        // share one callback; painter items between them are emitted in place.
        let data_callback = |range: std::ops::Range<usize>| {
            egui_wgpu::Callback::new_paint_callback(
                area,
                DataCallback {
                    range,
                    ortho_left,
                    axis_scale_left,
                    ortho_right,
                    axis_scale_right,
                    ortho_extra: ortho_extra.clone(),
                    axis_scale_extra: axis_scale_extra.clone(),
                    viewport_px,
                    dots_per_inch: plot.dots_per_inch,
                    area,
                    x_window: (transform.x.min, transform.x.max),
                    decimate_columns,
                    plot_id: plot.id,
                    data_foreground: plot.data_foreground(),
                },
            )
        };
        let base = plot.base_draw_list();
        if plot.gpu_stack.is_empty() {
            // GPU items uploaded without a backend carry no stacking keys:
            // draw them all, first.
            painter.add(data_callback(0..usize::MAX));
        }
        let mut gpu_run: Option<std::ops::Range<usize>> = None;
        for entry in &base {
            if let BaseEntry::Gpu(slot) = *entry {
                match &mut gpu_run {
                    Some(run) => run.end = slot + 1,
                    None => gpu_run = Some(slot..slot + 1),
                }
                continue;
            }
            if let Some(run) = gpu_run.take() {
                painter.add(data_callback(run));
            }
            match *entry {
                BaseEntry::Triangles(i) => {
                    chrome::draw_triangles(
                        painter,
                        &transform,
                        std::slice::from_ref(&plot.triangles[i]),
                    );
                }
                BaseEntry::Shape(i) => {
                    chrome::draw_shapes_from(
                        painter,
                        rect,
                        &transform,
                        std::slice::from_ref(&plot.shapes[i]),
                        false,
                        plot.data_foreground(),
                    );
                }
                BaseEntry::Line(i) => {
                    chrome::draw_lines(
                        painter,
                        &transform,
                        std::slice::from_ref(&plot.lines()[i]),
                        false,
                        plot.data_foreground(),
                    );
                }
                BaseEntry::Gpu(_) => unreachable!("GPU entries are grouped into runs above"),
            }
        }
        if let Some(run) = gpu_run.take() {
            painter.add(data_callback(run));
        }

        // The limits may have moved since the layout measured the labels: the
        // extra axes and the titles clear the labels as drawn, and the gutters
        // catch up on the next frame.
        let text = chrome::axis_text(painter, plot, area);
        if laid_text.fits(chrome_layout.plot, area, &chrome_request)
            && !text.fits(chrome_layout.plot, area, &chrome_request)
        {
            ui.ctx().request_repaint();
        }

        // Chrome (egui), drawn on top of / in the gutters around the data layer.
        // Per-axis tick mode routes date-time axes through dtime_ticks. When the
        // axes are hidden the frame/ticks/labels are not drawn (silx
        // setAxesDisplayed(False) hides the axes and zeroes their margins).
        if axes_displayed {
            chrome::draw_axes_with_x_tick_mode(
                painter,
                &transform,
                &style,
                plot.x_max_ticks,
                plot.y_max_ticks,
                plot.x_tick_mode(),
                plot.x_time_zone(),
                plot.x_time_offset(),
            );
            if plot.has_right_axis() {
                chrome::draw_y2_ticks(painter, &transform_right, &style, plot.y_max_ticks);
            }
            // Extra stacked axes: each draws against its own transform, past
            // the text of the axis before it. An axis with no range (no
            // transform) is skipped (nothing to scale).
            let slots = chrome::extra_slots(area, &chrome_request, &text);
            for (i, slot) in slots.iter().enumerate() {
                if let Some(Some(t)) = extra_transforms.get(i) {
                    chrome::draw_extra_y_ticks(
                        painter,
                        t,
                        slot.side,
                        slot.baseline_x,
                        slot.label_x,
                        plot.extra[i].label.as_deref(),
                        &style,
                        plot.y_max_ticks,
                    );
                }
            }
        }
        // Colorbar: the interactive histogram colorbar (drag-to-set levels) when
        // the plot opts in, else the silx `ColorBarWidget`. The interactive bar is the
        // shared `HistogramColorBar` widget rendered into the gutter rect, pinned
        // to the data-area guides so it aligns with the frame (`with_bar_bounds`).
        // The drag is surfaced for the caller to apply (single-owner).
        let mut colorbar_dragged_levels = None;
        let mut colorbar_dragged_gamma = None;
        if let (Some(cbar), Some(cmap)) = (chrome_layout.colorbar, plot.colormap.as_ref()) {
            let range = plot.colorbar_value_range.unwrap_or((cmap.vmin, cmap.vmax));
            let bar = crate::widget::histogram_colorbar::HistogramColorBar::new(cmap.clone())
                .with_data_range(range)
                .with_histogram(plot.colorbar_histogram.clone())
                .with_levels(cmap.vmin, cmap.vmax)
                .with_bar_bounds(cbar.top(), cbar.bottom());
            let dragged = bar.ui_at(ui, cbar);
            colorbar_dragged_levels = dragged.dragged_levels;
            colorbar_dragged_gamma = dragged.dragged_gamma;
        }

        // Title + axis labels in the reserved gutters (hidden with the axes).
        // Axis labels resolve the active curve's per-axis label over the graph
        // default (silx `Axis._currentLabel`); the title has no active override.
        if axes_displayed {
            let x_label = plot.displayed_x_label();
            let y_label = plot.displayed_y_label();
            let y2_label = plot.displayed_y2_label();
            chrome::draw_labels_clearing(
                painter,
                chrome_layout.plot,
                area,
                &chrome::Labels {
                    title: plot.title.as_deref(),
                    x: x_label.as_deref(),
                    y: y_label.as_deref(),
                    y2: y2_label.as_deref(),
                },
                &chrome_request,
                &style,
                &text,
            );
        }

        // Overlay layer (silx `_renderItems(overlay=True)`): shapes, lines,
        // markers and ROIs in one back-to-front list by creation order, marker
        // labels last. Shapes/lines/markers are bound to the main (left) axes
        // except right-axis markers.
        chrome::draw_overlay_items(
            painter,
            &transform,
            Some(&transform_right),
            &chrome::OverlayItems {
                shapes: &plot.shapes,
                lines: plot.lines(),
                markers: &plot.markers,
                rois: &plot.rois,
                look: plot.look,
                frame: rect,
                data_foreground: plot.data_foreground(),
            },
            plot.roi_color,
            &style,
        );

        // Hover crosshair + coordinate readout over the data area. The X readout
        // honors the X tick mode (numeric, or wall-clock under TimeSeries) so it
        // reads the same as the X tick labels.
        if plot.crosshair
            && let Some(p) = response.hover_pos()
            && area.contains(p)
        {
            // silx draws it after the overlay items, selection areas among
            // them (BackendOpenGL.py:776-818). A sublayer also covers the
            // previews that callers paint after `show`.
            let parent = response.layer_id;
            let layer = egui::LayerId::new(parent.order, response.id.with("crosshair"));
            ui.ctx().set_sublayer(parent, layer);
            if let Some(to_global) = ui.ctx().layer_transform_to_global(parent) {
                ui.ctx().set_transform_layer(layer, to_global);
            }
            chrome::draw_crosshair(
                &painter.clone().with_layer_id(layer),
                &transform,
                p,
                &style,
                plot.crosshair_readout.then(|| chrome::CrosshairReadout {
                    x_tick_mode: plot.x_tick_mode(),
                    x_time_offset: plot.x_time_offset(),
                    x_time_zone: plot.x_time_zone(),
                }),
                &plot.crosshair_style,
                plot.data_foreground(),
            );
        }

        // Box-zoom selection rectangle (drawn last, on top of everything).
        // silx's Zoom interaction draws it via setSelectionArea(fill="none")
        // — an unfilled dashed rectangle, not a solid fill
        // (PlotInteraction.py:430). Routed through the same selection-overlay
        // renderer as the draw-mode preview so both stay identical.
        let zoom_color = plot.zoom_color.map(|c| c.resolve(plot.data_foreground()));
        if let (Some(sel), Some(zoom_color)) = (zoomed_area, zoom_color) {
            let corners = [
                sel.left_top(),
                sel.right_top(),
                sel.right_bottom(),
                sel.left_bottom(),
            ];
            draw_selection_polygon(
                painter,
                response.rect,
                &corners,
                true,
                interaction::FillMode::None,
                crate::core::color::scale_alpha(zoom_color, 0.25),
            );
        }
        if let (Some(sel), Some(zoom_color)) = (selection, zoom_color) {
            let corners = [
                sel.left_top(),
                sel.right_top(),
                sel.right_bottom(),
                sel.left_bottom(),
            ];
            draw_selection_polygon(
                painter,
                response.rect,
                &corners,
                true,
                interaction::FillMode::None,
                zoom_color,
            );
        }

        PlotResponse {
            response,
            transform,
            data_foreground: plot.data_foreground(),
            roi_changed,
            roi_editing_started,
            roi_editing_finished,
            roi_created,
            roi_creation_started,
            roi_session_finished,
            roi_cancelled: roi_cancelled.or(mode_cancelled),
            roi_displaced,
            roi_removed,
            roi_make_current,
            roi_set_interaction_mode,
            menu_zoom,
            limits_set,
            marker_moved,
            marker_cursor,
            marker_drag_started,
            marker_drag_origin,
            marker_drag_finished,
            item_drag,
            pointer_event,
            // Set in `RoiCreate` mode from the draw state machine (silx
            // drawingProgress / drawingFinished); empty in other modes.
            // `show_with_draw` overwrites it with its own draw-state events.
            draw_events,
            interaction_mode,
            colorbar_dragged_levels,
            colorbar_dragged_gamma,
        }
    }

    /// Render the plot in a draw/select mode driven by `draw`, painting the
    /// in-progress shape as a rubber-band overlay and returning any
    /// [`DrawEvent`](interaction::DrawEvent) produced this frame.
    ///
    /// The plot is shown in [`PlotInteractionMode::Draw`] so a primary drag
    /// feeds the draw state machine instead of box-zooming or grabbing items (secondary drag still
    /// pans, wheel still zooms). Press / move / release on the data area are fed
    /// to `draw` (silx `Select*` `onPress` / `onMove` / `onRelease`); the
    /// resulting preview/finished shape is drawn with `style`
    /// (silx `setSelectionArea`, `PlotInteraction.py:98-141`).
    ///
    /// Wiring a `Finished` event to ROI / mask creation is left to the caller
    /// (silx high-level widgets / mask tools).
    pub fn show_with_draw(
        mut self,
        ui: &mut Ui,
        plot: &mut Plot,
        draw: &mut interaction::DrawState,
        style: interaction::SelectionStyle,
    ) -> DrawResponse {
        let select_draw = self.select_draw;
        let (item_hit, marker_selectable, draggable_item) =
            (self.item_hit, self.marker_selectable, self.draggable_item);
        let mode = if select_draw {
            PlotInteractionMode::Select
        } else {
            PlotInteractionMode::Draw
        };
        self.draw_polygon = draw.mode() == interaction::DrawMode::Polygon;
        self.draw_holds_pointer = select_draw && draw.is_active();
        let mut plot_response = self.show_with_interaction(ui, plot, mode);
        let response = &plot_response.response;
        let transform = plot_response.transform;

        // Feed pointer events to the draw state machine via the shared helper
        // (the same press/move/release/hover logic the RoiCreate mode uses).
        // The grab frame has already moved a grabbed marker / ROI, so hit-testing
        // them again at the press would miss; the grab itself is the answer.
        let grabbed =
            plot_response.marker_drag_started.is_some() || plot_response.roi_changed.is_some();
        let on_item = |p: Pos2| {
            grabbed
                || interaction::handle_at(
                    &plot.markers,
                    &[],
                    &transform,
                    &plot.transform_y2(transform.area),
                    p,
                    |m| m.is_draggable,
                    |_| false,
                )
                .is_some()
                || interaction::roi_grab_at(&plot.rois, &transform, p, |r| {
                    r.editable || r.selectable
                })
                .is_some()
                || item_hit.is_some_and(|f| f(p))
                || marker_selectable.is_some_and(|f| f(p))
                || draggable_item.is_some_and(|f| f(p).is_some())
        };
        let events = if take_close_polygon(response) {
            draw.validate().into_iter().collect()
        } else {
            feed_draw_state_yielding(
                draw,
                response,
                &transform,
                select_draw.then_some(&on_item as &dyn Fn(Pos2) -> bool),
            )
        };
        // Paint the in-progress preview overlay (the rubber band).
        paint_draw_preview(
            ui.painter(),
            response.rect,
            &transform,
            draw,
            style.fill,
            style.color.resolve(plot.data_foreground()),
        );

        plot_response.draw_events = events;

        DrawResponse {
            plot: plot_response,
        }
    }
}

/// Paint a draw-mode rubber-band overlay: the fill per `style.fill` plus the
/// dashed outline silx uses (`linestyle="--"`, `PlotInteraction.py:98-141`).
/// `points` are data-space vertices (already in the preview shape for the mode).
fn draw_overlay(
    painter: &egui::Painter,
    frame: Rect,
    transform: &Transform,
    mode: interaction::DrawMode,
    points: &[(f64, f64)],
    fill: interaction::FillMode,
    color: egui::Color32,
) {
    use interaction::DrawMode;

    if points.is_empty() {
        return;
    }
    let pix: Vec<Pos2> = points
        .iter()
        .map(|&(x, y)| transform.data_to_pixel(x, y))
        .collect();

    // Polylines and the two-ended lines are open; the rest are closed areas.
    let closed = !matches!(
        mode,
        DrawMode::FreeHand | DrawMode::Line | DrawMode::HLine | DrawMode::VLine
    );
    draw_selection_polygon(painter, frame, &pix, closed, fill, color);
}

/// Paint a selection-area overlay from screen-space polygon vertices `pix`:
/// the fill per `style.fill` plus silx's dashed outline (`linestyle="--"`,
/// `PlotInteraction.setSelectionArea`, `PlotInteraction.py:98-141`). `closed`
/// marks an area (filled, outline wraps back to the first vertex) vs. an open
/// polyline. Shared by the box-zoom rubber band and the draw-mode preview so
/// both render identically.
fn draw_selection_polygon(
    painter: &egui::Painter,
    frame: Rect,
    pix: &[Pos2],
    closed: bool,
    fill: interaction::FillMode,
    color: egui::Color32,
) {
    use interaction::FillMode;

    if pix.is_empty() {
        return;
    }

    if closed && pix.len() >= 3 {
        // silx maps every `fill != "none"` to its hatch shader.
        if fill != FillMode::None {
            chrome::hatch_polygon(painter, frame, pix, color);
        }
    }

    // Dashed outline (silx linestyle="--").
    let mut outline = pix.to_vec();
    if closed && outline.len() >= 2 {
        outline.push(outline[0]);
    }
    let dpi = crate::core::items::dots_per_inch(painter.ctx());
    for shape in preview_outline_shapes(&outline, color, dpi) {
        painter.add(shape);
    }
}

/// The dashed outline silx draws for selection-area and brush previews:
/// `linestyle="--"`, `linewidth=1` (`PlotInteraction.py:120-130`,
/// `PlotWidget.addShape` defaults, `:1715-1716`), so the pattern is
/// [`crate::core::items::LineStyle::Dashed`] at one point of width at `dpi`.
pub(crate) fn preview_outline_shapes(
    path: &[Pos2],
    color: egui::Color32,
    dpi: f32,
) -> Vec<egui::Shape> {
    let width = crate::core::items::points_to_px(1.0, dpi);
    let stroke = Stroke::new(width, color);
    let (dashes, gaps, offset) = crate::core::items::LineStyle::Dashed
        .painter_dashes(width)
        .expect("Dashed is a dashed style");
    // silx fills the gaps with white on a dark colour, black on a light one
    // (`PlotInteraction.py:114-128`, `colors.greyed`), under the dashes.
    let [r, g, b, _] = color.to_srgba_unmultiplied().map(|c| f32::from(c) / 255.0);
    let gap = if 0.21 * r + 0.72 * g + 0.07 * b < 0.5 {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let mut shapes = vec![egui::Shape::line(path.to_vec(), Stroke::new(width, gap))];
    shapes.extend(egui::Shape::dashed_line_with_offset(
        path, stroke, &dashes, &gaps, offset,
    ));
    shapes
}

/// Paint silx's polygon "first_point" marker (`SelectPolygon.updateFirstPoint`,
/// `PlotInteraction.py:510-518`), shown from the first vertex on.
fn draw_polygon_first_point(
    painter: &egui::Painter,
    transform: &Transform,
    first: (f64, f64),
    color: egui::Color32,
) {
    // silx `updateFirstPoint`: an "o" marker of the default marker size at
    // the first vertex, colour (r, g, b, 0.5).
    let ppp = painter.ctx().pixels_per_point();
    let dpi = crate::core::items::dots_per_inch(painter.ctx());
    let radius = crate::core::items::Symbol::Circle.render_size_px(15.0, dpi, ppp) / ppp / 2.0;
    let fill = crate::core::color::with_alpha(color, 128);
    painter.add(egui::Shape::circle_filled(
        transform.data_to_pixel(first.0, first.1),
        radius,
        fill,
    ));
}

/// Paint the in-progress draw preview (rubber band) for a [`DrawState`]:
/// `draw.preview()`, plus the polygon close target around the first vertex
/// (silx `updateFirstPoint`). Shared by [`PlotView::show_with_draw`] and the high-level mask shape-draw
/// path so every draw preview renders identically (silx `setSelectionArea`).
pub(crate) fn paint_draw_preview(
    painter: &egui::Painter,
    frame: Rect,
    transform: &Transform,
    draw: &interaction::DrawState,
    fill: interaction::FillMode,
    color: egui::Color32,
) {
    if let Some(points) = draw.preview() {
        draw_overlay(painter, frame, transform, draw.mode(), &points, fill, color);
        // Polygon close target around the first vertex (silx updateFirstPoint).
        if draw.mode() == interaction::DrawMode::Polygon
            && let Some(&first) = points.first()
        {
            draw_polygon_first_point(painter, transform, first, color);
        }
    }
}

/// What the pointer did over the plot this frame, from silx's `ClickOrDrag`
/// machine ([`interaction::ClickOrDrag`]) rather than egui's click/drag rules
/// (egui starts a drag past 6 px or after 0.8 s; silx at 5 px).
#[derive(Clone, Debug, Default)]
pub(crate) struct GestureFrame {
    events: Vec<interaction::GestureEvent>,
    /// The button of a drag still in progress after this frame's events (egui's
    /// `dragged_by`: false on the frame the drag ends).
    dragging: Option<interaction::MouseButton>,
    /// The middle button is panning beside that drag (silx
    /// `_FocusManagerWithMiddlePan`).
    middle_panning: bool,
    /// The buttons still down that were pressed in the data area, oldest first
    /// (silx `_pressedButtons`).
    pressed: Vec<interaction::MouseButton>,
    /// Where in the data area the pointer moved to this frame.
    moved: Option<Pos2>,
    /// This frame's raw presses, moves and releases, in order.
    steps: Vec<PointerStep>,
    /// The latest pointer position, projected onto the data area: where a
    /// gesture is, whether or not the pointer left the area.
    pub(crate) pointer: Option<Pos2>,
}

/// One raw pointer event as silx's `onMousePress` / `onMouseMove` /
/// `onMouseRelease` hand it to the interaction: a press in the data area, a move
/// over it or with a button held, the release of such a press.
#[derive(Clone, Copy, Debug)]
enum PointerStep {
    Press(interaction::MouseButton, Pos2),
    Move(Pos2),
    Release(interaction::MouseButton, Pos2),
}

#[derive(Clone, Default)]
struct GestureMemory {
    machine: interaction::ClickOrDrag,
    middle_panning: bool,
    pressed: Vec<interaction::MouseButton>,
    pointer: Option<Pos2>,
    /// `(cumulative_pass_nr, frame)` of the last advance, so the machine steps
    /// once per pass however many consumers ask.
    cached: Option<(u64, GestureFrame)>,
}

impl GestureFrame {
    fn find<T>(&self, f: impl Fn(&interaction::GestureEvent) -> Option<T>) -> Option<T> {
        self.events.iter().find_map(f)
    }

    pub(crate) fn clicked_by(&self, b: interaction::MouseButton) -> Option<Pos2> {
        self.find(|e| match *e {
            interaction::GestureEvent::Click { button, pos } if button == b => Some(pos),
            _ => None,
        })
    }

    /// The button and press position of each drag that began this frame.
    fn drags_started(&self) -> impl Iterator<Item = (interaction::MouseButton, Pos2)> {
        self.events.iter().filter_map(|e| match *e {
            interaction::GestureEvent::BeginDrag { button, init } => Some((button, init)),
            _ => None,
        })
    }

    /// The press position when a drag with `b` began this frame.
    pub(crate) fn drag_started_by(&self, b: interaction::MouseButton) -> Option<Pos2> {
        self.find(|e| match *e {
            interaction::GestureEvent::BeginDrag { button, init } if button == b => Some(init),
            _ => None,
        })
    }

    /// A drag with `b` is in progress (including the frame it starts).
    pub(crate) fn dragged_by(&self, b: interaction::MouseButton) -> bool {
        self.dragging == Some(b) || (self.middle_panning && b == interaction::MouseButton::Middle)
    }

    pub(crate) fn drag_stopped_by(&self, b: interaction::MouseButton) -> bool {
        self.events
            .iter()
            .any(|e| matches!(*e, interaction::GestureEvent::EndDrag { button, .. } if button == b))
    }
}

/// Every drag leaves the plot's drag list through here, released or cancelled.
fn drag_over(plot: &mut Plot, owner: &DragOwner) {
    if let DragOwner::Roi(rd) = owner
        && let Some(index) = plot.roi_index(rd.roi)
    {
        plot.rois[index].release_handles();
    }
}

/// silx `setInteractiveMode` cancels the old handler: when the mode differs from
/// the previous frame's, drop every in-progress gesture of this plot (marker /
/// ROI / box-zoom drags, the `RoiCreate` draw and its ROI, the click-or-drag
/// machine).
fn cancel_on_mode_change(
    response: &egui::Response,
    plot: &mut Plot,
    mode: PlotInteractionMode,
) -> Option<RoiRemoval> {
    let id = response.id;
    let mode_key = id.with("last-mode");
    let cancelled = response.ctx.data_mut(|d| {
        let previous = d.get_temp::<PlotInteractionMode>(mode_key);
        d.insert_temp(mode_key, mode);
        if previous.is_none_or(|p| p == mode) {
            return None;
        }
        d.remove::<interaction::DrawState>(id.with("roi-draw"));
        d.remove::<GestureMemory>(id.with("gesture"));
        d.remove::<interaction::LastClick>(id.with("last-left-click"));
        let drags = d.remove_temp::<Vec<PointerDrag>>(id.with("drag"));
        Some(drags.unwrap_or_default())
    });
    let drags = cancelled?;
    for drag in drags {
        drag_over(plot, &drag.owner);
    }
    plot.end_roi_draw()
}

/// Advance the plot's [`interaction::ClickOrDrag`] with this pass's raw pointer
/// events (press / move / release, in order) and return what they amounted to.
/// A press starts a gesture only in the data `area` with the plot the topmost
/// layer under it, and every later position is projected onto `area` (silx
/// `onMousePress` / `onMouseMove` / `onMouseRelease`, PlotWidget.py:3701-3757),
/// so no consumer sees a gesture point outside it.
///
/// Where [`middle_pans_id`] is set the middle button never reaches `ClickOrDrag`:
/// it drags from its press to its release.
pub(crate) fn pointer_gesture(response: &egui::Response, area: Rect) -> GestureFrame {
    use interaction::{GestureEvent, MouseButton};
    let ctx = &response.ctx;
    let key = response.id.with("gesture");
    let pass = ctx.cumulative_pass_nr();
    let mut mem = ctx
        .data_mut(|d| d.get_temp::<GestureMemory>(key))
        .unwrap_or_default();
    if let Some((nr, frame)) = &mem.cached
        && *nr == pass
    {
        return frame.clone();
    }
    let events = ctx.input(|i| i.events.clone());
    let middle_pans = ctx
        .data(|d| d.get_temp::<bool>(middle_pans_id(response.id)))
        .unwrap_or(false);
    let on_plot = |pos: Pos2| area.contains(pos) && ctx.layer_id_at(pos) == Some(response.layer_id);
    // silx `_isPositionInPlotArea` (PlotWidget.py:3689-3699).
    let in_area = |pos: Pos2| pos.clamp(area.min, area.max);
    let mut out = Vec::new();
    let mut frame = GestureFrame::default();
    for event in events {
        match event {
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                ..
            } if on_plot(pos) => {
                let Some(button) = MouseButton::from_egui(button) else {
                    continue;
                };
                mem.pressed.push(button);
                mem.pointer = Some(pos);
                if middle_pans && button == MouseButton::Middle {
                    mem.middle_panning = true;
                    out.push(GestureEvent::BeginDrag { button, init: pos });
                } else {
                    mem.machine.press(pos, button);
                }
                frame.steps.push(PointerStep::Press(button, pos));
            }
            egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                ..
            } => {
                let Some(button) = MouseButton::from_egui(button) else {
                    continue;
                };
                if mem.pressed.contains(&button) {
                    frame.steps.push(PointerStep::Release(button, in_area(pos)));
                }
                mem.pressed.retain(|&b| b != button);
                mem.pointer = Some(in_area(pos));
                if mem.middle_panning && button == MouseButton::Middle {
                    mem.middle_panning = false;
                    // Its init is never read: the pan follows the pointer.
                    let end = in_area(pos);
                    out.push(GestureEvent::EndDrag {
                        button,
                        init: end,
                        end,
                    });
                } else {
                    mem.machine.release(in_area(pos), button, &mut out);
                }
            }
            egui::Event::PointerMoved(pos) => {
                if on_plot(pos) {
                    frame.moved = Some(pos);
                }
                if on_plot(pos) || !mem.pressed.is_empty() {
                    frame.steps.push(PointerStep::Move(in_area(pos)));
                }
                mem.pointer = Some(in_area(pos));
                mem.machine.move_to(in_area(pos), &mut out);
            }
            _ => {}
        }
        frame.events.append(&mut out);
    }
    if mem.machine.is_dragging() {
        frame.dragging = mem.machine.active_button();
    }
    frame.middle_panning = mem.middle_panning;
    frame.pressed = mem.pressed.clone();
    frame.pointer = mem.pointer;
    mem.cached = Some((pass, frame.clone()));
    ctx.data_mut(|d| d.insert_temp(key, mem));
    frame
}

/// Where the view says that the middle button pans beside the plot's draw (silx
/// `DrawMode` / `DrawSelectMode`).
fn middle_pans_id(plot: egui::Id) -> egui::Id {
    plot.with("middle-pans")
}

/// Where the context menu's "Close the polygon" entry leaves its request for
/// the next frame, which the polygon draw owning the plot consumes.
fn close_polygon_id(plot: egui::Id) -> egui::Id {
    plot.with("close-polygon")
}

/// Take the pending "Close the polygon" request of the plot behind `response`
/// (silx `ClosePolygonInteractionAction`, actions/control.py:653-680); the
/// polygon draw then calls [`DrawState::validate`](interaction::DrawState::validate).
pub(crate) fn take_close_polygon(response: &egui::Response) -> bool {
    response
        .ctx
        .data_mut(|d| d.remove_temp::<bool>(close_polygon_id(response.id)))
        .unwrap_or(false)
}

/// Feed this frame's primary-pointer press / move / release / bare-hover from
/// `response` into the draw state machine `draw`, projecting each cursor pixel to
/// data through `transform`, and return every [`DrawEvent`](interaction::DrawEvent)
/// it produced, oldest first (silx `Select*` `onPress` / `onMove` / `onRelease`). Shared by
/// [`PlotView::show_with_draw`] and the [`PlotInteractionMode::RoiCreate`] block
/// in [`apply_interaction`] so both drive the state machine identically.
pub(crate) fn feed_draw_state(
    draw: &mut interaction::DrawState,
    response: &egui::Response,
    transform: &Transform,
) -> Vec<interaction::DrawEvent> {
    feed_draw_state_yielding(draw, response, transform, None)
}

/// [`feed_draw_state`] where a left press on an item (`on_item`) belongs to the
/// item, not the draw (silx `DrawSelectMode`).
fn feed_draw_state_yielding(
    draw: &mut interaction::DrawState,
    response: &egui::Response,
    transform: &Transform,
    on_item: Option<&dyn Fn(Pos2) -> bool>,
) -> Vec<interaction::DrawEvent> {
    use interaction::MouseButton::Left;
    let area = transform.area;
    let gesture = pointer_gesture(response, area);
    let mut events = Vec::new();
    // Every event a call produced, oldest first (silx notifies once per
    // `ClickOrDrag` callback; a call can carry more than one).
    let mut push = |draw: &mut interaction::DrawState, e: Option<interaction::DrawEvent>| {
        events.extend(draw.take_preceding());
        events.extend(e);
    };
    // A click presses and releases in place.
    let click = gesture.clicked_by(Left);
    let steps_of = |press: Option<Pos2>, held: Option<Pos2>, release: Option<Pos2>| {
        [
            press.map(|p| PointerStep::Press(Left, p)),
            held.map(PointerStep::Move),
            release.map(|p| PointerStep::Release(Left, p)),
        ]
        .into_iter()
        .flatten()
        .collect()
    };
    let steps: Vec<PointerStep> = match draw.mode().feed() {
        interaction::DrawFeed::Raw => gesture.steps.clone(),
        // silx `ClickOrDrag`: a drag presses where it began.
        interaction::DrawFeed::ClickOrDrag => steps_of(
            gesture.drag_started_by(Left).or(click),
            gesture.pointer.filter(|_| gesture.dragged_by(Left)),
            gesture
                .pointer
                .filter(|_| gesture.drag_stopped_by(Left))
                .or(click),
        ),
        interaction::DrawFeed::Click => steps_of(click, None, click),
    };
    // silx `ItemsInteractionForCombo.Idle.onPress`: a left press on an item takes
    // the whole gesture (to its release) away from an idle draw.
    let blocked_id = response.id.with("draw-blocked");
    let mut blocked = response
        .ctx
        .data_mut(|d| d.get_temp::<bool>(blocked_id))
        .unwrap_or(false);
    let ratio = response.ctx.pixels_per_point();
    let at = |p: Pos2| interaction::DrawInput::from_pixel(transform, p).with_pixel_ratio(ratio);
    for &step in &steps {
        match step {
            PointerStep::Press(Left, p) => {
                if !draw.is_active() {
                    blocked = on_item.is_some_and(|on_item| on_item(p));
                }
                if !blocked {
                    let e = draw.on_press(at(p));
                    push(draw, e);
                }
            }
            PointerStep::Move(p) if !blocked => {
                let e = draw.on_move(at(p));
                push(draw, e);
            }
            PointerStep::Release(Left, p) if !std::mem::take(&mut blocked) => {
                let e = draw.on_release(at(p));
                push(draw, e);
            }
            _ => {}
        }
    }
    response
        .ctx
        .data_mut(|d| d.insert_temp(blocked_id, blocked));
    // A still pointer over a view that moved under it: a bare hover re-snaps the
    // preview, and a held one-point draw re-selects (silx
    // `Select1Point.onWheel`).
    let still = match draw.mode() {
        interaction::DrawMode::HLine | interaction::DrawMode::VLine => gesture.pointer,
        _ if response.is_pointer_button_down_on() => None,
        _ => response.hover_pos().filter(|p| area.contains(*p)),
    };
    if steps.is_empty()
        && !blocked
        && draw.is_active()
        && let Some(p) = still
    {
        let e = draw.on_move(at(p));
        push(draw, e);
    }
    events
}

/// Whether `mode` runs silx's `ItemsInteraction`: markers, ROI handles and
/// items hover, take a click and are dragged by the primary button. The modes
/// that draw (`MaskDraw`, `Draw`, a `RoiCreate` shape) own that button instead.
/// Point and cross creation draw nothing: silx runs them in select mode
/// (`tools/roi.py` `_restart`).
pub(crate) fn mode_hovers_items(mode: PlotInteractionMode) -> bool {
    use interaction::RoiDrawKind::{Cross, Point};
    match mode {
        PlotInteractionMode::MaskDraw | PlotInteractionMode::Draw => false,
        PlotInteractionMode::RoiCreate(kind) => matches!(kind, Point | Cross),
        PlotInteractionMode::Zoom | PlotInteractionMode::Pan | PlotInteractionMode::Select => true,
    }
}

/// The set of primary-drag plot gestures [`apply_interaction`] runs in `mode`,
/// surfaced for tests: `(pans, box_zooms, grabs_roi_edge)`. In
/// [`PlotInteractionMode::MaskDraw`] all three are `false` — the primary drag is
/// fully reserved for mask painting (silx's pencil draw interaction). Pure, so
/// the per-mode gating is verifiable without a `Ui`/GPU.
#[cfg(test)]
fn primary_drag_gestures(mode: PlotInteractionMode) -> (bool, bool, bool) {
    (
        mode == PlotInteractionMode::Pan,  // primary-drag pan
        mode == PlotInteractionMode::Zoom, // primary-drag box zoom
        mode_hovers_items(mode),           // primary-drag ROI-edge grab
    )
}

/// Who takes a drag begun with `button` at `press`. silx asks for a draggable
/// item under the press first and zooms or pans only when there is none
/// (`ItemsInteraction.beginDrag`, then `ZoomAndSelect` / `PanAndSelect`
/// `beginDrag`, PlotInteraction.py:1310-1338,1541-1550,1612-1621); its markers
/// and ROI handles are drawn above the other items, so they are picked first.
///
/// A middle drag pans in every mode (silx `ItemsInteraction`,
/// `_FocusManagerWithMiddlePan`). A secondary drag pans too, an rsplot
/// deviation: silx reserves the right button for clicks.
fn drag_owner(
    plot: &Plot,
    view: &Transform,
    mode: PlotInteractionMode,
    items: bool,
    draggable_item: Option<&dyn Fn(Pos2) -> Option<crate::core::backend::ItemHandle>>,
    button: interaction::MouseButton,
    press: Pos2,
) -> Option<DragOwner> {
    if button != interaction::MouseButton::Left {
        return Some(DragOwner::Pan { last: press });
    }
    // A non-editable ROI has no handles and cannot be dragged (silx
    // `setEditable(False)`).
    let hit = items
        .then(|| {
            interaction::handle_at(
                &plot.markers,
                &plot.rois,
                view,
                &plot.transform_y2(view.area),
                press,
                |m| m.is_draggable,
                |r| r.editable,
            )
            .or_else(|| {
                interaction::roi_grab_at(&plot.rois, view, press, |r| r.editable)
                    .map(|(i, grab)| OverlayHit::Roi(i, grab))
            })
        })
        .flatten();
    match hit {
        Some(OverlayHit::Marker(index)) => {
            if let Some(&handle) = plot.marker_handles.get(index) {
                return Some(DragOwner::Marker(handle));
            }
        }
        Some(OverlayHit::Roi(roi, grab)) => {
            return Some(DragOwner::Roi(RoiDrag {
                roi: plot.rois[roi].seq.order(),
                grab,
                last_data: view.pixel_to_data(press),
                arc_press: interaction::arc_control_points(&plot.rois[roi].roi),
            }));
        }
        None => {}
    }
    if items && let Some(handle) = draggable_item.and_then(|pick| pick(press)) {
        return Some(DragOwner::Item {
            handle,
            last: view.pixel_to_data(press),
        });
    }
    match mode {
        PlotInteractionMode::Zoom => Some(DragOwner::BoxZoom { start: press }),
        PlotInteractionMode::Pan => Some(DragOwner::Pan { last: press }),
        _ => None,
    }
}

/// Apply the active pointer interaction to `plot.limits` (and, for an ROI edge
/// drag, to `plot.rois`). `view` is the transform matching what is currently on
/// screen, used to convert pointer pixels to data coordinates. Returns the
/// in-progress box-zoom selection rect and the ROI index changed this frame.
fn apply_interaction(
    ui: &Ui,
    response: &egui::Response,
    plot: &mut Plot,
    area: Rect,
    view: &crate::core::transform::Transform,
    mode: PlotInteractionMode,
    hooks: Hooks<'_>,
) -> Interaction {
    let Hooks {
        menu_ext,
        item_hit,
        marker_selectable,
        draggable_item,
        roi_limits,
        draw_polygon,
        items,
        host_zoom,
    } = hooks;
    // Interaction operates on the displayed view's limits (which fold in any
    // aspect-ratio expansion), so pan/zoom act on exactly what is on screen.
    let base = (view.x.min, view.x.max, view.y.min, view.y.max);

    // Arrow keys pan a focused plot by a fraction of the view, one step per
    // press (silx `PlotWidget.keyPressEvent`, PlotWidget.py:3897-3911).
    let mut arrow_panned = false;
    let mut limits_set = false;
    if plot.pan_with_arrow_keys() {
        // silx `StrongFocus`: a press on the plot focuses it.
        if response.enabled() && response.is_pointer_button_down_on() {
            response.request_focus();
        }
        if response.has_focus() {
            // The arrows pan instead of moving egui's focus.
            let filter = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
            for (key, dir) in [
                (egui::Key::ArrowLeft, interaction::PanDirection::Left),
                (egui::Key::ArrowRight, interaction::PanDirection::Right),
                (egui::Key::ArrowUp, interaction::PanDirection::Up),
                (egui::Key::ArrowDown, interaction::PanDirection::Down),
            ] {
                for _ in 0..ui.input(|i| i.num_presses(key)) {
                    limits_set |= arrow_pan(plot, dir);
                    arrow_panned = true;
                }
            }
        }
    }

    let gesture = pointer_gesture(response, area);
    use interaction::MouseButton as Btn;

    // Every drag has one owner, chosen when it starts and kept to its release.
    let id = response.id;
    let drag_id = id.with("drag");
    let mut drags = ui
        .data_mut(|d| d.get_temp::<Vec<PointerDrag>>(drag_id))
        .unwrap_or_default();
    let mut marker_drag_started = None;
    let mut marker_drag_origin = None;
    let mut roi_editing_started = None;
    for (button, press) in gesture.drags_started() {
        drags.retain(|d| {
            let replaced = d.button == button;
            if replaced {
                drag_over(plot, &d.owner);
            }
            !replaced
        });
        let Some(owner) = drag_owner(plot, view, mode, items, draggable_item, button, press) else {
            continue;
        };
        match owner {
            DragOwner::Marker(handle) => {
                marker_drag_started = Some(handle);
                marker_drag_origin = Some(press);
            }
            DragOwner::Roi(rd) => roi_editing_started = plot.roi_index(rd.roi),
            _ => {}
        }
        drags.push(PointerDrag { button, owner });
    }
    let dragged_marker = drags.iter().find_map(|d| match d.owner {
        DragOwner::Marker(handle) => Some(handle),
        _ => None,
    });
    let marker_dragging = dragged_marker.is_some();

    // Zoom: wheel over the data area scales about the data point under the cursor.
    // Skipped in full when wheel zoom is disabled for this plot — no scroll read,
    // no momentum guard, no zoom (box-drag / toolbar / context-menu zoom remain).
    if plot.scroll_zoom {
        let scroll = wheel_scroll(ui);
        if plot.reset_scroll_guard {
            // A recent Reset Zoom / Zoom Back armed the settle guard: swallow the
            // decaying pointer-scroll momentum instead of zooming, so it cannot undo
            // the reset (macOS momentum keeps arriving for ~1 s while the pointer sits
            // over the data area). Disarm once the scroll settles back to zero, so a
            // fresh, intentional scroll zooms normally again.
            if scroll == 0.0 {
                plot.reset_scroll_guard = false;
            }
        } else if response.hovered()
            && scroll != 0.0
            && let Some(p) = response.hover_pos()
            && area.contains(p)
        {
            // silx `_onWheel` (PlotInteraction.py:1905-1917): keep-aspect zooms
            // every axis; otherwise Shift/Alt override the per-axis zoom flags,
            // and with every axis disabled the wheel does not zoom at all.
            let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
            let enabled = interaction::wheel_enabled_axes(
                plot.keeps_data_aspect(),
                shift,
                alt,
                plot.zoom_enabled_axes(),
            );
            if !enabled.is_disabled() {
                let centre = view.pixel_to_data(p);
                // The y2 zoom centre is the same pixel mapped through the
                // right-axis transform (silx `applyZoomToPlot`'s
                // `pixelToData(cx, cy, axis="right")`, `_utils/panzoom.py:158-166`).
                let cy2 = plot.transform_y2(area).pixel_to_data(p).1;
                let factor = interaction::wheel_zoom_factor(scroll);
                // No history push here: silx pushes only from `Zoom._zoom`
                // (the box-zoom commit, PlotInteraction.py:475-478), never
                // from the wheel path — a per-frame push would turn one
                // smooth-scroll flick into dozens of Zoom Back steps.
                let (next, next_y2) = interaction::zoom_view_about(
                    (base, plot.y2),
                    factor,
                    centre,
                    cy2,
                    plot.x_scale(),
                    plot.y_scale(),
                    enabled,
                );
                limits_set |= commit(plot, next, next_y2);
            }
        }
    }

    let mut marker_moved = None;
    let mut marker_cursor = None;
    let mut marker_drag_finished = None;
    let mut item_drag_step = None;
    let mut roi_changed = None;
    let mut roi_editing_finished = None;
    let mut selection = None;
    let mut zoomed_area = None;
    drags.retain_mut(|PointerDrag { button, owner }| {
        if let DragOwner::Roi(rd) = owner
            && plot.roi_index(rd.roi).is_none()
        {
            return false;
        }
        // Where this frame's drag step ends; `None` on the release frame.
        let step = gesture.pointer.filter(|_| gesture.dragged_by(*button));
        let ended = gesture.drag_stopped_by(*button);
        match owner {
            DragOwner::Marker(handle) => {
                // Re-resolve the mirror index from the stable handle each frame,
                // so a mid-drag rebuild of `plot.markers` can never move the
                // wrong marker; a marker removed mid-drag no-ops.
                if let Some(cur) = step
                    && let Some(index) = plot.marker_handles.iter().position(|h| h == handle)
                    && let Some(marker) = plot.markers.get_mut(index)
                {
                    // Live-render this frame via the mirror; PlotWidget::show
                    // persists it to the backend item via the returned handle.
                    let (x, y) = view.pixel_to_data(cur);
                    marker.set_position(x, y);
                    marker_moved = Some(*handle);
                    marker_cursor = Some(cur);
                }
                if ended {
                    marker_drag_finished = Some(*handle);
                }
            }
            DragOwner::Item { handle, last } => {
                if let Some(cur) = step {
                    let to = view.pixel_to_data(cur);
                    item_drag_step = Some(ItemDragStep {
                        handle: *handle,
                        from: *last,
                        to,
                    });
                    *last = to;
                }
            }
            DragOwner::Roi(rd) => {
                // Present: a drag whose ROI is gone returned above.
                let Some(index) = plot.roi_index(rd.roi) else {
                    return false;
                };
                if let Some(cur) = step {
                    let managed = &mut plot.rois[index];
                    let cur_data = view.pixel_to_data(cur);
                    match rd.grab {
                        // Edge resize: move the grabbed handle to the absolute
                        // cursor, mode-gated (ThreePointMode Arc reshapes via
                        // the circumcircle; everything else uses `move_edge`).
                        RoiGrab::Edge(edge) => interaction::roi_apply_edge_drag(
                            managed,
                            rd.arc_press,
                            view,
                            edge,
                            cur_data,
                            ui.input(|i| i.modifiers.shift),
                        ),
                        // Whole-ROI translate: shift by this frame's delta, then
                        // advance the anchor (silx body drag).
                        RoiGrab::Translate => {
                            managed.roi.translate(
                                cur_data.0 - rd.last_data.0,
                                cur_data.1 - rd.last_data.1,
                            );
                            rd.last_data = cur_data;
                        }
                    }
                    roi_changed = Some(index);
                }
                if ended {
                    if let RoiGrab::Edge(edge) = rd.grab
                        && interaction::roi_finish_edge_drag(&mut plot.rois[index], edge)
                    {
                        roi_changed = Some(index);
                    }
                    roi_editing_finished = Some(index);
                }
            }
            // Box zoom: the drag selects a rectangle; release zooms to it.
            DragOwner::BoxZoom { start } => {
                let start = *start;
                if let Some(cur) = step {
                    selection = Some(Rect::from_two_pos(start, cur));
                    // silx `Zoom.drag`: the left-axes area is drawn too when it
                    // differs from the raw box. The right axis being visible
                    // with y2 disabled also disables the area's Y (the area
                    // lives on the left axis).
                    let axes = plot.zoom_enabled_axes();
                    if plot.keeps_data_aspect() || axes != EnabledAxes::default() {
                        zoomed_area = Some(interaction::zoomed_area(
                            start,
                            cur,
                            area,
                            plot.keeps_data_aspect(),
                            axes,
                            plot.has_right_axis(),
                        ));
                    }
                }
                if ended && let Some(end) = gesture.pointer {
                    // silx `Zoom.endDrag` accepts the gesture only when the
                    // dragged rectangle's pixel AREA reaches SURFACE_THRESHOLD = 5
                    // (PlotInteraction.py:363, :490-498): a zero-height or
                    // zero-width drag is rejected outright, never repaired into a
                    // collapsed-axis zoom.
                    let (dx, dy) = ((start.x - end.x).abs(), (start.y - end.y).abs());
                    if dx * dy >= 5.0 {
                        // Push the pre-zoom view before applying the box zoom (silx
                        // `Zoom._zoom` pushes to the limits history here).
                        plot.push_limits();
                        // silx `_getAxesExtent` widens the pixel box to the plot's
                        // aspect first under keep-aspect (PlotInteraction.py:359-372).
                        let (box_a, box_b) = if plot.keeps_data_aspect() {
                            interaction::extend_box_to_aspect(
                                start,
                                end,
                                area.width(),
                                area.height(),
                            )
                        } else {
                            (start, end)
                        };
                        let (ax, ay) = view.pixel_to_data(box_a);
                        let (bx, by) = view.pixel_to_data(box_b);
                        // Constrain to the axes enabled for zoom (silx
                        // `ZoomEnabledAxesMenu`): a disabled axis keeps its current
                        // displayed range. silx `_getAxesExtent` applies this
                        // substitution only when keep-aspect is OFF
                        // (PlotInteraction.py:390-397) — with keep-aspect on the
                        // flags are ignored so the aspect ratio stays intact.
                        let boxed = interaction::box_zoom(ax, ay, bx, by);
                        let current = (view.x.min, view.x.max, view.y.min, view.y.max);
                        let next = if plot.keeps_data_aspect() {
                            boxed
                        } else {
                            interaction::constrain_zoom_axes(
                                boxed,
                                current,
                                plot.zoom_enabled_axes().x,
                                plot.zoom_enabled_axes().y,
                            )
                        };
                        // silx `Zoom._zoom` also sets the right axis from the same
                        // pixel span (y2_0/y2_1, PlotInteraction.py:410-433); the y2
                        // flag governs it and applies only when keep-aspect is off.
                        let next_y2 = if plot.keeps_data_aspect() || plot.zoom_enabled_axes().y2 {
                            let t = plot.transform_y2(area);
                            let (_, ya) = t.pixel_to_data(start);
                            let (_, yb) = t.pixel_to_data(end);
                            (ya.min(yb), ya.max(yb))
                        } else {
                            plot.y2
                        };
                        limits_set |= commit(plot, next, next_y2);
                    }
                }
            }
            DragOwner::Pan { last } => {
                if let Some(cur) = step
                    && cur != *last
                {
                    // Pan the whole view: silx `Pan.drag` shifts x, left-y, AND
                    // y2 in the same gesture (`PlotInteraction.py:260-335`).
                    let (next, next_y2) = interaction::pan_view((base, plot.y2), view, cur - *last);
                    limits_set |= commit(plot, next, next_y2);
                    *last = cur;
                }
            }
        }
        if ended {
            drag_over(plot, owner);
        }
        !ended
    });
    ui.data_mut(|d| d.insert_temp(drag_id, drags.clone()));

    // silx connects `_plotSignals` before `_handleInteraction`, so a click that
    // creates a point is resolved against the ROIs it found, not the new one.
    let clicked_roi = (items && !marker_dragging)
        .then(|| gesture.clicked_by(Btn::Left))
        .flatten()
        .and_then(|p| {
            // silx `_getMarkerAt`: draggable, else selectable, else any.
            let at = |marker: fn(&Marker) -> bool, roi: fn(&ManagedRoi) -> bool| {
                let right = plot.transform_y2(view.area);
                interaction::handle_at(&plot.markers, &plot.rois, view, &right, p, marker, roi)
            };
            let handle = at(|m| m.is_draggable, |r| r.editable)
                .or_else(|| at(|m| m.is_selectable, |r| r.selectable))
                .or_else(|| at(|_| true, |_| true));
            let body = |condition: fn(&ManagedRoi) -> bool| {
                interaction::roi_grab_at(&plot.rois, view, p, condition)
            };
            match handle {
                Some(OverlayHit::Marker(_)) => None,
                Some(OverlayHit::Roi(i, _)) => Some(i),
                None => body(|r| r.editable)
                    .or_else(|| body(|r| r.selectable))
                    .or_else(|| body(|_| true))
                    .map(|(i, _)| i),
            }
        });

    // On-plot ROI creation (silx RegionOfInterestManager arming a draw shape):
    // when in RoiCreate mode, run a DrawState (kept in egui temp memory across
    // frames) fed by the same press/move/release helper as `show_with_draw`. A
    // finished draw appends a new ROI to `plot.rois` and re-arms the DrawState
    // for the next shape (silx's continuous default); the in-progress preview is
    // surfaced for the caller to paint via `draw_overlay`.
    let mut roi_created = None;
    let mut roi_creation_started = None;
    let mut roi_session_finished = false;
    let mut cancel_roi_draw = false;
    // The ROIs the new one displaces, newest first.
    let mut displaced = 0..0;
    let mut draw_events = Vec::new();
    // ROI keyboard shortcut for this frame (silx
    // `InteractiveRegionOfInterestManager.eventFilter`): scan the key events,
    // consuming the first one `roi_key_action` recognizes so it does not leak to
    // other widgets. Enter ends the session, bound only in the `ENTER` /
    // `AUTO_ENTER` validation modes; Delete/Backspace/Ctrl+Z (⌘Z on macOS) undo
    // the last ROI. Active only while an ROI session is armed (`RoiCreate`),
    // matching silx installing the filter on the manager.
    let roi_keys =
        matches!(mode, PlotInteractionMode::RoiCreate(_)) && !detached::blocked_by_modal(ui);
    let roi_key = if roi_keys {
        ui.input_mut(|i| {
            let mut action = None;
            i.events.retain(|e| {
                if action.is_none()
                    && let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = e
                    && let Some(a) = interaction::roi_key_action(*key, modifiers.command)
                    && (a != interaction::RoiKeyAction::Validate || roi_limits.enter_ends())
                {
                    action = Some(a);
                    return false; // consume this key event
                }
                true
            });
            action
        })
    } else {
        None
    };
    if let PlotInteractionMode::RoiCreate(kind) = mode {
        let draw_id = id.with("roi-draw");
        if plot.take_roi_draw_restart() {
            ui.data_mut(|d| d.remove::<interaction::DrawState>(draw_id));
        }
        let mut draw = ui
            .data_mut(|d| d.get_temp::<interaction::DrawState>(draw_id))
            .unwrap_or_else(|| interaction::DrawState::new(interaction::roi_draw_mode(kind)));
        // The context menu's "Close the polygon" (silx
        // `ClosePolygonInteractionAction` → `interaction()._validate()`) asks
        // on the previous frame, the menu being drawn after this point.
        let close_polygon = take_close_polygon(response);
        let events = if roi_key == Some(interaction::RoiKeyAction::Validate) {
            // silx `quit()`: the draw in progress is abandoned, not finished.
            roi_session_finished = true;
            cancel_roi_draw = true;
            draw = interaction::DrawState::new(interaction::roi_draw_mode(kind));
            Vec::new()
        } else if close_polygon {
            draw.validate().into_iter().collect()
        } else {
            // The view this frame's pan and wheel zoom left, which is the one
            // drawn (silx pans before the draw handler sees the move).
            feed_draw_state(&mut draw, response, &plot.transform(area))
        };

        // silx `RegionOfInterestManager._handleInteraction`: the ROI is created
        // by the draw's first event, follows every later one through
        // `setFirstShapePoints`, and is finalized by `drawingFinished`.
        let mut finished = false;
        for event in &events {
            let built = match event {
                interaction::DrawEvent::InProgress { shape, .. } => {
                    interaction::roi_from_first_shape(kind, shape)
                }
                interaction::DrawEvent::Finished { params, .. } => {
                    interaction::roi_from_draw(kind, params)
                }
            };
            let event_finished = matches!(event, interaction::DrawEvent::Finished { .. });
            finished |= event_finished;
            let Some(roi) = built else { continue };
            let index = match plot.drawn_roi() {
                Some(index) => {
                    plot.rois[index].roi = roi;
                    roi_changed = roi_changed.or(Some(index));
                    index
                }
                None => {
                    let mut managed = ManagedRoi::new(roi);
                    managed.set_being_created(true);
                    let index = plot.add_roi(managed);
                    roi_creation_started = Some(index);
                    // Beyond the maximum, silx `__added` removes `rois[-2]` until
                    // it fits: the ROIs just before the new one, newest first.
                    if let Some(m) = roi_limits.max_rois {
                        displaced = m.get() - 1..index;
                    }
                    index
                }
            };
            if event_finished {
                plot.rois[index].set_being_created(false);
                roi_created = Some(index);
                // Removing the displaced ROIs leaves at most `max`.
                let kept = roi_limits
                    .max_rois
                    .map_or(plot.rois.len(), |m| plot.rois.len().min(m.get()));
                roi_session_finished = roi_limits.auto_ends(kept);
            }
        }
        if finished {
            // Re-arm a fresh DrawState for the next shape (continuous creation).
            draw = interaction::DrawState::new(interaction::roi_draw_mode(kind));
        }

        ui.data_mut(|d| d.insert_temp(draw_id, draw));
        // Surface this frame's draw event (silx drawingProgress / drawingFinished)
        // so `show` can route it onto PlotResponse for high-level consumption,
        // alongside the roi_created derived from it.
        draw_events = events;
    }

    // Cursor shape (silx `_setCursorForMarker` on `_getMarkerAt`,
    // `PlotInteraction.py:1165-1184`). A drag keeps the cursor of what it
    // grabbed (none for a pan or a box zoom); only an idle pointer takes the one
    // under it: the topmost draggable marker or ROI handle, else a pointing hand
    // over a selectable one.
    if items {
        let roi_cursor = |grab| match grab {
            RoiGrab::Edge(edge) => interaction::cursor_for_edge(edge, view),
            RoiGrab::Translate => interaction::CursorShape::SizeAll,
        };
        let shape = if !drags.is_empty() {
            drags.iter().find_map(|d| match &d.owner {
                DragOwner::Marker(handle) => plot
                    .marker_handles
                    .iter()
                    .position(|h| h == handle)
                    .and_then(|i| plot.markers.get(i))
                    .map(interaction::marker_cursor),
                DragOwner::Roi(rd) => Some(roi_cursor(rd.grab)),
                _ => None,
            })
        } else {
            response
                .hover_pos()
                .filter(|p| area.contains(*p))
                .and_then(|p| {
                    let at = |marker: fn(&Marker) -> bool, roi: fn(&ManagedRoi) -> bool| {
                        let right = plot.transform_y2(view.area);
                        interaction::handle_at(
                            &plot.markers,
                            &plot.rois,
                            view,
                            &right,
                            p,
                            marker,
                            roi,
                        )
                    };
                    match at(|m| m.is_draggable, |r| r.editable) {
                        Some(OverlayHit::Marker(i)) => {
                            Some(interaction::marker_cursor(&plot.markers[i]))
                        }
                        Some(OverlayHit::Roi(_, grab)) => Some(roi_cursor(grab)),
                        // A non-editable shape hides its handles; a non-editable
                        // range keeps its line markers.
                        None => (marker_selectable.is_some_and(|hit| hit(p))
                            || at(|_| false, |r| r.selectable && is_range(&r.roi)).is_some())
                        .then_some(interaction::CursorShape::Pointing),
                    }
                })
        };
        if let Some(shape) = shape {
            ui.ctx().set_cursor_icon(shape.to_egui());
        }
    }

    // Undo-last-ROI keyboard shortcut (silx `removeRoi(rois[-1])`): signal the
    // last ROI's index for removal; the high-level owner performs the mutation +
    // event, like the context-menu Remove path, keeping one removal owner.
    let mut roi_removed = match roi_key {
        Some(interaction::RoiKeyAction::UndoLast) if !plot.rois.is_empty() => {
            Some(plot.rois.len() - 1)
        }
        _ => None,
    };
    // silx `_plotSignals`: grabbing or clicking a selectable ROI makes it
    // current; a click that hits no ROI changes nothing.
    let roi_make_current = roi_editing_started
        .or(clicked_roi)
        .filter(|&i| plot.rois[i].selectable);
    // silx `_plotSignals` / `__updateMode`: a click on the already-current ROI
    // advances it to the next available interaction mode, wrapping.
    let mut roi_set_interaction_mode = clicked_roi
        .filter(|&i| plot.current_roi() == Some(i))
        .and_then(|i| {
            let managed = &plot.rois[i];
            let modes = managed.available_interaction_modes();
            let at = modes
                .iter()
                .position(|&m| Some(m) == managed.interaction_mode())?;
            Some((i, modes[(at + 1) % modes.len()]))
        });
    let roi_menu_id = response.id.with("roi_context_target");
    let close_polygon_id = close_polygon_id(response.id);
    if response.secondary_clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        // silx `_feedContextMenu`: only the current ROI, editable and under
        // the cursor by a handle or by its `contains` (`_isMouseHoverRoi`).
        // Held by draw order, which a removal under the open menu keeps.
        let target = plot.current_roi().and_then(|i| {
            let managed = &plot.rois[i];
            let hovered = managed.editable
                && (interaction::roi_grab_at(std::slice::from_ref(managed), view, p, |_| true)
                    .is_some()
                    || managed.roi.contains(view.pixel_to_data(p)));
            hovered.then(|| managed.seq.order())
        });
        ui.data_mut(|d| d.insert_temp(roi_menu_id, target));
    }

    // Right-click context menu (silx `PlotWidget.contextMenuEvent`): a secondary
    // *click* opens a zoom menu. silx's default menu carries `Zoom Back`;
    // rsplot adds `Reset Zoom` to absorb the view reset (silx binds reset to
    // the toolbar/home, never to a double-click, so the former double-click reset
    // is relocated here). A secondary *drag* still pans — egui opens the menu on a
    // click, not a drag — and the `mouseClicked "right"` event still fires
    // alongside, matching silx emitting the click signal while showing the menu.
    let mut menu_zoom = None;
    response.context_menu(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        // ROI entries (silx `_createMenuForRoi`): remove above the zoom items,
        // plus, for the kinds that mix in silx's `InteractionModeMixIn` (Arc,
        // Band), an interaction-mode submenu (`createMenuForInteractionMode`).
        // The menu only signals intent; `high_level.rs` applies it through the
        // owning APIs so the ROI events fire.
        let target: Option<u64> = ui.data(|d| d.get_temp(roi_menu_id)).flatten();
        if let Some(index) = target.and_then(|order| plot.roi_index(order)) {
            let name = &plot.rois[index].name;
            let title = if name.is_empty() {
                format!("ROI #{index}")
            } else {
                name.clone()
            };
            ui.label(title);
            // Interaction-mode submenu for InteractionModeMixIn ROIs (silx
            // `createMenuForInteractionMode`): one exclusive entry per available
            // mode, the current one checked. Hidden for kinds with no modes.
            let managed = &plot.rois[index];
            let modes = managed.available_interaction_modes();
            if !modes.is_empty() {
                let current = managed.interaction_mode();
                ui.menu_button("Interaction mode", |ui| {
                    for &mode in modes {
                        if ui
                            .radio(current == Some(mode), mode.label())
                            .on_hover_text(mode.description())
                            .clicked()
                        {
                            roi_set_interaction_mode = Some((index, mode));
                            ui.close();
                        }
                    }
                });
            }
            if ui.button("Remove").clicked() {
                roi_removed = Some(index);
                ui.close();
            }
            ui.separator();
        }
        // Zoom Back: pop the last pushed view, falling back to a reset-zoom on an
        // empty history (silx `ZoomBackAction` -> `LimitsHistory.pop`, which
        // `resetZoom`s when empty; mirrors `actions::control::zoom_back`).
        if ui.button("Zoom Back").clicked() {
            menu_zoom = Some(MenuZoom::Back);
            ui.close();
        }
        // silx `ClosePolygonInteractionAction`, offered in any polygon draw
        // mode (`contextMenuEvent`, PlotWidget.py:686-692).
        if (draw_polygon || mode == PlotInteractionMode::RoiCreate(RoiDrawKind::Polygon))
            && ui
                .button("Close the polygon")
                .on_hover_text("Close the current polygon drawn")
                .clicked()
        {
            ui.data_mut(|d| d.insert_temp(close_polygon_id, true));
            ui.close();
        }
        // Reset Zoom: refit to the current data range (silx `resetZoom`), matching
        // the toolbar Home button. `reset_zoom` refits the autoscale-on axes to
        // the live data bounds and arms `reset_scroll_guard`. The limits history
        // is deliberately NOT cleared: silx `ResetZoomAction` only calls
        // `resetZoom()` (actions/control.py), so Zoom Back can still step
        // through the session after a reset. (The history clears on entering
        // Zoom mode instead, silx `Zoom.__init__`.) Restoring a first-show
        // snapshot instead of refitting would revert to whatever view was
        // captured on the last first-show — which is the zoomed view when the
        // plot was rebuilt while zoomed — so a refit is both silx-correct and
        // free of that stale-home failure.
        if ui.button("Reset Zoom").clicked() {
            menu_zoom = Some(MenuZoom::Reset);
            ui.close();
        }
        // Caller-supplied custom entries (silx `plotContextMenu.py` adding
        // actions to the plot's default menu). Appended inside the single
        // built-in menu: a second `Response::context_menu` registration on the
        // same response would make egui close the menu the first registration
        // opened, so this hook is the only way to extend it.
        if let Some(ext) = menu_ext {
            ui.separator();
            ext(ui);
        }
    });
    if !host_zoom {
        match menu_zoom.take() {
            Some(MenuZoom::Back) => {
                if !plot.zoom_back() {
                    plot.reset_zoom();
                }
            }
            Some(MenuZoom::Reset) => plot.reset_zoom(),
            None => {}
        }
    }
    let menu_open = response.context_menu_opened();
    // egui moves an open menu to a second right click, where Qt hides it and
    // opens another.
    let menu_moved = response.secondary_clicked();
    let menu_closed = ui.data_mut(|d| {
        let id = response.id.with("context-menu-open");
        let was_open = d.remove_temp::<bool>(id).is_some();
        if menu_open {
            d.insert_temp(id, true);
        }
        was_open && (!menu_open || menu_moved)
    });

    // Low-level pointer event over the data area (silx prepareMouseSignal). A
    // click/double-click is reported at the interaction pointer position; a bare
    // move (no button held) is reported at the hover position. Click and
    // double-click take precedence over a move in the same frame, mirroring silx
    // emitting the click/double-click signal in `click()` rather than a move.
    let mut pointer_event = detect_pointer_event(response, view, area, mode, items, item_hit);
    // silx re-sends the position of a still pointer (`__simulateMouseMove`,
    // PlotWidget.py:3886-3895) when the context menu hides, which Qt does
    // before the chosen action runs, and after an arrow pan moved the data.
    let resend = if menu_closed {
        // The closing menu still covers the plot for egui's hover test.
        ui.input(|i| i.pointer.latest_pos()).map(|p| (p, *view))
    } else if arrow_panned {
        response.hover_pos().map(|p| (p, plot.transform(area)))
    } else {
        None
    };
    if pointer_event.is_none()
        && let Some((p, transform)) = resend.filter(|(p, _)| area.contains(*p))
    {
        let button = pointer_gesture(response, area).pressed.last().copied();
        let moved = interaction::PlotPointerEvent::moved(button, &transform, p);
        pointer_event = Some(moved);
    }

    // ROIs are removed last, so every step above indexes one list; the indices
    // reported are then moved past the removals.
    let roi_cancelled = cancel_roi_draw.then(|| plot.end_roi_draw()).flatten();
    let roi_displaced: Vec<RoiRemoval> =
        displaced.rev().filter_map(|i| plot.remove_roi(i)).collect();
    let removals: Vec<usize> = roi_cancelled
        .iter()
        .chain(&roi_displaced)
        .map(|r| r.index)
        .collect();
    let shift = |i: Option<usize>| i.and_then(|i| RoiRemoval::shift(&removals, i));

    Interaction {
        item_drag: item_drag_step,
        selection,
        zoomed_area,
        roi_changed: shift(roi_changed),
        roi_editing_started: shift(roi_editing_started),
        roi_editing_finished: shift(roi_editing_finished),
        roi_created: shift(roi_created),
        roi_creation_started: shift(roi_creation_started),
        roi_session_finished,
        roi_cancelled,
        roi_displaced,
        roi_removed: shift(roi_removed),
        roi_make_current: shift(roi_make_current),
        roi_set_interaction_mode: roi_set_interaction_mode
            .and_then(|(i, mode)| Some((shift(Some(i))?, mode))),
        menu_zoom,
        limits_set,
        marker_moved,
        marker_cursor,
        marker_drag_started,
        marker_drag_origin,
        marker_drag_finished,
        draw_events,
        pointer_event,
    }
}

/// Detect the low-level pointer event over the data `area` this frame, projecting
/// the cursor pixel to data through `view` (silx `prepareMouseSignal`,
/// `PlotEvents.py:58-71`). Returns, in priority order: a double-click, a single
/// click, then a bare move. `None` when nothing happened over the data area.
///
/// The draw modes report no click (silx `DrawMode`, `PlotInteraction.py:1707-1728`)
/// and the select mode no double click (`ItemsInteraction.click`, l.1186-1205).
///
/// A left click is a double click when it follows another left click within
/// 0.4 s, and is then reported at the first click's position; a click on an
/// item (`item_hit`) never is (silx `_PlotInteractionWithClickEvents.click`).
fn detect_pointer_event(
    response: &egui::Response,
    view: &Transform,
    area: Rect,
    mode: PlotInteractionMode,
    items: bool,
    item_hit: Option<&dyn Fn(Pos2) -> bool>,
) -> Option<interaction::PlotPointerEvent> {
    use interaction::{LastClick, LeftClick, MouseButton, PlotPointerEvent};

    // Clicks come from silx's ClickOrDrag machine at the release pixel, which is
    // what silx passes to prepareMouseSignal.
    let gesture = pointer_gesture(response, area);
    let clicked = |button| gesture.clicked_by(button).filter(|_| items);
    if let Some(p) = clicked(MouseButton::Left) {
        // Of the modes that click, silx's select interaction (point and cross
        // creation too) has no double click.
        if matches!(
            mode,
            PlotInteractionMode::Select | PlotInteractionMode::RoiCreate(_)
        ) {
            return Some(PlotPointerEvent::clicked(MouseButton::Left, view, p));
        }
        let last_id = response.id.with("last-left-click");
        let mut last = response
            .ctx
            .data_mut(|d| d.get_temp::<LastClick>(last_id))
            .unwrap_or_default();
        let now = response.ctx.input(|i| i.time);
        let over_item = item_hit.is_some_and(|hit| hit(p));
        let outcome = last.left_click(now, p, view.pixel_to_data(p), over_item);
        response.ctx.data_mut(|d| d.insert_temp(last_id, last));
        if let LeftClick::Double { pixel, data } = outcome {
            return Some(PlotPointerEvent::DoubleClicked {
                button: MouseButton::Left,
                data,
                pixel: (pixel.x, pixel.y),
            });
        }
        return Some(PlotPointerEvent::clicked(MouseButton::Left, view, p));
    }
    if let Some(p) = clicked(MouseButton::Right) {
        return Some(PlotPointerEvent::clicked(MouseButton::Right, view, p));
    }

    // A move over the data area, with the last button pressed in it that is
    // still down (silx `onMouseMove`, PlotWidget.py:3714-3737).
    if let Some(p) = gesture.moved
        && area.contains(p)
        && response.enabled()
    {
        let button = gesture.pressed.last().copied();
        return Some(PlotPointerEvent::moved(button, view, p));
    }

    None
}

/// The frame's wheel scroll along the axis silx reads: y, else x
/// (BackendOpenGL.py:325-332). egui moves the delta to x under Shift and turns
/// it into a zoom factor under Ctrl/Cmd; silx zooms on both.
fn wheel_scroll(ui: &egui::Ui) -> f32 {
    let zoom_speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
    ui.input(|i| {
        let delta = i.smooth_scroll_delta;
        if delta.y != 0.0 {
            delta.y
        } else if delta.x != 0.0 {
            delta.x
        } else if i.modifiers.command {
            i.zoom_delta().ln() / zoom_speed
        } else {
            0.0
        }
    })
}

/// Pan the plot by one arrow-key step in `dir`, mirroring silx
/// `PlotWidget.pan(direction, factor=0.1)`. Left/right pan the X axis; up/down
/// pan the left Y axis and (if present) the y2 axis by the same factor, with the
/// sign flipped when the Y axis is inverted. The shift is log-aware per axis
/// (silx `applyPan`). Like silx's arrow-key path, this does not push to the
/// limits history.
fn arrow_pan(plot: &mut Plot, dir: interaction::PanDirection) -> bool {
    use interaction::PanDirection::*;
    const FACTOR: f64 = 0.1;
    let y_scale = plot.y_scale();
    let (x_min, x_max, y_min, y_max) = plot.limits;

    match dir {
        Left | Right => {
            let x_factor = if dir == Right { FACTOR } else { -FACTOR };
            let (nx0, nx1) = interaction::apply_pan(plot.x_scale(), x_min, x_max, x_factor);
            commit(plot, (nx0, nx1, y_min, y_max), plot.y2)
        }
        Up | Down => {
            // silx flips the sign when the Y axis is displayed inverted.
            let sign = if plot.y_inverted { -1.0 } else { 1.0 };
            let y_factor = sign * if dir == Up { FACTOR } else { -FACTOR };
            let (ny0, ny1) = interaction::apply_pan(plot.y_scale(), y_min, y_max, y_factor);
            // y2 pans with the same factor (silx pans the right axis too), in
            // the same single-owner commit as the left axes.
            let next_y2 = interaction::apply_pan(y_scale, plot.y2.0, plot.y2.1, y_factor);
            commit(plot, (x_min, x_max, ny0, ny1), next_y2)
        }
    }
}

/// Adopt the next view — left/X `next` limits plus the full next right-axis
/// range `next_y2` — only if it is non-degenerate, otherwise keep the current
/// one (guards against a collapsed/inverted view). Clamps into the
/// float32-safe range (silx `checkAxisLimits` after pan/zoom) and hands the
/// result to [`Plot::set_limits`].
///
/// The single owner through which every gesture (drag-pan, wheel zoom, box
/// zoom, arrow-key pan) writes the view, so the left, right, and X axes can
/// never diverge across gesture paths — silx funnels all of them through
/// `PlotWidget.setLimits(xmin, xmax, ymin, ymax, y2min, y2max)`. `next_y2` is
/// the *full* next right-axis range, so callers without a y2 gesture thread
/// `plot.y2` through unchanged.
fn commit(plot: &mut Plot, next: interaction::Limits, next_y2: (f64, f64)) -> bool {
    // Clamp first so an extreme pan/zoom cannot push a bound past the
    // float32-safe window (silx `PlotInteraction.py:241-250`).
    let next = interaction::clamp_limits(
        next,
        plot.x_scale() == Scale::Log10,
        plot.y_scale() == Scale::Log10,
    );
    if !interaction::is_valid(next) {
        return false;
    }
    // The right axis adopts its own checked range in the same write (silx
    // `setLimits` runs `_checkLimits` on y2 too, `PlotWidget.py:2705-2712`);
    // the left-Y log flag drives its log lower bound as in silx.
    let next_y2 =
        interaction::clamp_axis_limits(next_y2.0, next_y2.1, plot.y_scale() == Scale::Log10);
    plot.set_limits(next, next_y2);
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_outline_gap_is_white_on_dark_and_black_on_light() {
        let path = [egui::pos2(0.0, 0.0), egui::pos2(100.0, 0.0)];
        let gap_of = |c| match &super::preview_outline_shapes(&path, c, 96.0)[0] {
            egui::Shape::Path(p) => match &p.stroke.color {
                egui::epaint::ColorMode::Solid(c) => *c,
                m => panic!("{m:?}"),
            },
            s => panic!("{s:?}"),
        };
        assert_eq!(gap_of(egui::Color32::RED), egui::Color32::WHITE);
        assert_eq!(gap_of(egui::Color32::YELLOW), egui::Color32::BLACK);
    }

    #[test]
    fn preview_outline_is_silx_dashed_at_one_point_width() {
        use crate::core::items::points_to_px;
        let path = [egui::pos2(0.0, 0.0), egui::pos2(100.0, 0.0)];
        let shapes = super::preview_outline_shapes(&path, egui::Color32::RED, 96.0);
        let shapes = &shapes[1..]; // [0] is the gap-colour underlay
        let u = points_to_px(1.0, 96.0);
        let egui::Shape::LineSegment { points, stroke } = &shapes[0] else {
            panic!("first dash: {:?}", shapes[0]);
        };
        assert!((stroke.width - u).abs() < 1e-4, "width {}", stroke.width);
        let on = points[1].x - points[0].x;
        assert!((on - 3.7 * u).abs() < 1e-3, "on {on}, want {}", 3.7 * u);
        let next = match &shapes[1] {
            egui::Shape::LineSegment { points, .. } => points[0].x,
            s => panic!("{s:?}"),
        };
        assert!(
            (next - points[1].x - 1.6 * u).abs() < 1e-3,
            "gap {}",
            next - points[1].x
        );
    }

    use super::*;
    use crate::core::plot::Plot;
    use crate::core::roi::ArcGeometry;
    use crate::test_util::HeadlessRun;

    /// Drive a headless egui frame with the given raw input, run `show`, and
    /// return the resulting [`PlotResponse`] and its data area. The wgpu paint
    /// callbacks are recorded but never executed in a headless run.
    fn run_frame(
        ctx: &egui::Context,
        plot: &mut Plot,
        raw: egui::RawInput,
    ) -> (PlotResponse, Rect) {
        let mut captured: Option<(PlotResponse, Rect)> = None;
        let _ = ctx.run_headless(raw, |ui| {
            let resp = PlotView::new().show(ui, plot);
            let area = resp.transform.area;
            captured = Some((resp, area));
        });
        captured.expect("ui ran")
    }

    /// Whether `color`, at any coverage, is mostly its channel `channel`.
    fn tinted(color: egui::Color32, channel: usize) -> bool {
        let [r, g, b, _] = color.to_array();
        let c = [r, g, b];
        (0..3).all(|i| i == channel || c[i] < c[channel] / 8)
    }

    /// Full-width lines of both layers dash from the widget's left edge.
    #[test]
    fn full_width_lines_dash_from_the_widget_edge() {
        use crate::core::items::LineStyle;
        use crate::core::marker::Marker;
        use crate::core::shape::Shape;
        let blue = egui::Color32::from_rgb(1, 2, 250);
        let green = egui::Color32::from_rgb(1, 250, 2);
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.add_shape(
            Shape::hlines(vec![3.0])
                .with_color(blue)
                .with_line_style(LineStyle::Dashed)
                .with_overlay(false),
        );
        plot.add_marker(
            Marker::hline(7.0)
                .with_color(green)
                .with_line_style(LineStyle::Dashed),
        );
        let ctx = egui::Context::default();
        let mut left = 0.0;
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            left = ui.available_rect_before_wrap().left();
            PlotView::new().show(ui, &mut plot);
        });
        let width = crate::core::items::points_to_px(1.0, 96.0);
        let (_, [on, off, ..]) = LineStyle::Dashed.dash_lengths(width).expect("dashed");
        for channel in [2, 1] {
            // The left edge of each pixel quad of the line.
            let columns: Vec<f32> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) => Some(m),
                    _ => None,
                })
                .flat_map(|m| m.vertices.as_chunks::<4>().0)
                .filter(|quad| tinted(quad[0].color, channel))
                .map(|quad| quad[0].pos.x)
                .collect();
            assert!(!columns.is_empty(), "channel {channel}");
            for x in columns {
                let phase = (x + 0.5 - left).rem_euclid(on + off);
                assert!(phase < on, "channel {channel}: dash at {x}");
            }
        }
    }

    /// silx stacks base shapes with images and curves by z, then insertion
    /// order, all under the frame: a shape added between two GPU items of equal
    /// z paints between their two GPU callbacks.
    #[test]
    fn base_shape_paints_between_gpu_runs() {
        use crate::core::shape::{DrawSeq, Shape};
        let blue = egui::Color32::from_rgb(1, 2, 250);
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        // Two GPU items of equal z, added first and third.
        plot.gpu_stack = vec![DrawSeq::stamped(0), DrawSeq::stamped(2)];
        plot.add_shape(
            Shape::rectangle(1.0, 1.0, 5.0, 5.0)
                .with_color(blue)
                .with_overlay(false),
        );
        // Added between the two GPU items.
        plot.shapes[0].seq = DrawSeq::stamped(1);
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            PlotView::new().show(ui, &mut plot);
        });
        let mut kinds: Vec<&str> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Callback(_) => Some("gpu"),
                egui::epaint::Shape::Path(p)
                    if matches!(&p.stroke.color, egui::epaint::ColorMode::Solid(c) if *c == blue) =>
                {
                    Some("shape")
                }
                egui::epaint::Shape::LineSegment { stroke, .. } if stroke.color == blue => {
                    Some("shape")
                }
                egui::epaint::Shape::Mesh(m) if m.vertices.iter().any(|v| tinted(v.color, 2)) => {
                    Some("shape")
                }
                _ => None,
            })
            .collect();
        // One outline is one segment per edge.
        kinds.dedup_by(|a, b| *a == "shape" && *b == "shape");
        // Clear callback, first GPU item, shape, second GPU item.
        assert_eq!(kinds, vec!["gpu", "gpu", "shape", "gpu"]);
    }

    #[test]
    fn roi_creation_message_only_while_creating() {
        use interaction::RoiDrawKind;

        // Armed creation: silx's unlimited "Select {name}s ({n} selected)".
        assert_eq!(
            PlotInteractionMode::RoiCreate(RoiDrawKind::Rect).roi_creation_message(0),
            Some("Select rectangles (0 selected)".to_owned())
        );
        assert_eq!(
            PlotInteractionMode::RoiCreate(RoiDrawKind::Polygon).roi_creation_message(3),
            Some("Select polygons (3 selected)".to_owned())
        );
        // Non-creation modes have no silx exec phase: no message.
        for mode in [
            PlotInteractionMode::Zoom,
            PlotInteractionMode::Pan,
            PlotInteractionMode::Select,
            PlotInteractionMode::MaskDraw,
        ] {
            assert_eq!(mode.roi_creation_message(2), None, "{mode:?}");
        }
    }

    #[test]
    fn dragging_the_colorbar_gamma_marker_reports_dragged_gamma() {
        use crate::core::colormap::Normalization;
        use crate::widget::histogram_colorbar::{axis_range, gamma_marker_value, value_to_frac};
        let ctx = egui::Context::default();
        let screen = egui::vec2(400.0, 300.0);
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut cm = crate::core::colormap::Colormap::viridis(0.0, 1.0);
        cm.normalization = Normalization::Gamma;
        cm.gamma = 1.0;
        plot.colormap = Some(cm);
        plot.colorbar_interactive = true;
        plot.colorbar_value_range = Some((0.0, 1.0));
        let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));

        let (lo, hi) = axis_range((0.0, 1.0), Normalization::Gamma);
        let marker = gamma_marker_value(0.0, 1.0, 1.0);
        let frac = value_to_frac(marker, lo, hi, Normalization::Gamma) as f32;
        let x = area.right() + 30.0;
        let y_of = |f: f32| area.bottom() - f * area.height();
        let from = egui::pos2(x, y_of(frac));
        let to = egui::pos2(x, y_of(0.25));
        let mut last = None;
        for events in [
            vec![egui::Event::PointerMoved(from)],
            vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            vec![egui::Event::PointerMoved(egui::pos2(x, y_of(0.4)))],
            vec![egui::Event::PointerMoved(to)],
        ] {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            last = run_frame(&ctx, &mut plot, raw).0.colorbar_dragged_gamma;
        }
        let v = lo + 0.25 * (hi - lo);
        let want = 0.5_f64.ln() / v.ln();
        let got = last.expect("gamma drag reported");
        assert!((got - want).abs() < 1e-3 * want, "{got} vs {want}");
    }

    /// silx `Plot2D` draws its colorbar with `ColorBarWidget`: the value range
    /// shows as min/max end labels, and the bar is the same one `ImageView` draws.
    #[test]
    fn the_side_colorbar_is_the_colorbar_widget() {
        fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, out)),
                _ => {}
            }
        }
        let cmap = crate::core::colormap::Colormap::viridis(0.0183, 1.0);
        let widget = crate::widget::colorbar::ColorBarWidget::new(cmap.clone());
        let (min_text, max_text) = widget.end_label_texts().expect("end labels shown");

        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.colormap = Some(cmap);
        let out = ctx.run_headless(screen_input(egui::vec2(400.0, 300.0)), |ui| {
            let _ = PlotView::new().show(ui, &mut plot);
        });
        let mut texts = Vec::new();
        out.shapes
            .iter()
            .for_each(|s| collect_texts(&s.shape, &mut texts));
        assert!(texts.contains(&min_text), "no {min_text:?} in {texts:?}");
        assert!(texts.contains(&max_text), "no {max_text:?} in {texts:?}");
    }

    /// silx `getColorBarWidget()`: the legend, `setMinMaxVisible(False)` and
    /// `setTicksNumber` stay on the side bar.
    #[test]
    fn the_side_colorbar_takes_the_plots_colorbar_settings() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let cmap = crate::core::colormap::Colormap::viridis(0.0183, 1.0);
        let show = |settings: crate::core::plot::ColorBarSettings| {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (100.0, 200.0, 100.0, 200.0);
            plot.colormap = Some(cmap.clone());
            plot.colorbar_settings = settings;
            let mut width = 0.0;
            let out = ctx.run_headless(screen_input(egui::vec2(400.0, 300.0)), |ui| {
                width = PlotView::new().show(ui, &mut plot).response.rect.width();
            });
            let mut all = Vec::new();
            out.shapes.iter().for_each(|s| texts(&s.shape, &mut all));
            // The bar's tick labels: the only texts below 1 besides the ends.
            let ticks = all
                .iter()
                .filter(|t| t.starts_with("0.") && t.len() <= 4)
                .count();
            (width, all, ticks)
        };
        let (min_text, max_text) = crate::widget::colorbar::ColorBarWidget::new(cmap.clone())
            .end_label_texts()
            .expect("end labels shown");
        let (plain_width, plain, plain_ticks) = show(Default::default());
        assert!(plain.contains(&min_text) && plain.contains(&max_text));
        let (width, set, ticks) = show(crate::core::plot::ColorBarSettings {
            legend: "Counts".to_owned(),
            min_max_visible: false,
            ticks_number: Some(2),
        });
        assert!(set.iter().any(|t| t == "Counts"), "{set:?}");
        assert!(
            !set.contains(&min_text) && !set.contains(&max_text),
            "{set:?}"
        );
        assert!(ticks < plain_ticks, "{ticks} of {plain_ticks}: {set:?}");
        assert_eq!(plain_width - width, 23.0);
    }

    /// silx `ColorBarWidget` lays its bar out inside the widget's contents
    /// margins (`COLORBAR_MARGIN`, Qt's 9 px layout margin), so the bar and its end labels never
    /// touch the window edge.
    #[test]
    fn the_side_colorbar_keeps_its_end_labels_off_the_window_edge() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.colormap = Some(crate::core::colormap::Colormap::viridis(0.0, 1.0));
        let screen = egui::vec2(700.0, 500.0);
        let out = ctx.run_headless(screen_input(screen), |ui| {
            let _ = PlotView::new().show(ui, &mut plot);
        });
        let widget = crate::widget::colorbar::ColorBarWidget::new(plot.colormap.clone().unwrap());
        let (min_text, max_text) = widget.end_label_texts().expect("end labels");
        let mut found = 0;
        for clipped in &out.shapes {
            let mut texts = Vec::new();
            fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
                match shape {
                    egui::Shape::Text(t) => out.push((
                        t.galley.text().to_owned(),
                        Rect::from_min_size(t.pos, t.galley.size()),
                    )),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            walk(&clipped.shape, &mut texts);
            for (text, r) in texts {
                if text == min_text || text == max_text {
                    found += 1;
                    assert!(r.right() <= screen.x - 9.0, "{text:?} at {r:?}");
                    assert!(
                        r.top() >= 9.0 || r.bottom() <= screen.y - 9.0,
                        "{text:?} at {r:?}"
                    );
                }
            }
        }
        assert!(found >= 2, "end labels not found");
    }

    /// silx `ColorBarWidget` shows the value under the pointer on hover; the
    /// side colorbar of a plot is that same widget, so it does too.
    #[test]
    fn hovering_the_side_colorbar_shows_the_value_under_the_pointer() {
        fn texts(out: &egui::FullOutput) -> Vec<String> {
            fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
                match shape {
                    egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            let mut all = Vec::new();
            out.shapes.iter().for_each(|s| walk(&s.shape, &mut all));
            all
        }
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.colormap = Some(crate::core::colormap::Colormap::viridis(0.0, 1.0));
        let screen = egui::vec2(400.0, 300.0);
        // The pointer moves once; egui shows the tooltip once it has rested.
        let mut frame = |hover: Option<egui::Pos2>, time: f64| {
            let mut raw = screen_input(screen);
            raw.time = Some(time);
            if let Some(pos) = hover.filter(|_| time == 0.5) {
                raw.events.push(egui::Event::PointerMoved(pos));
            }
            ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show(ui, &mut plot);
            })
        };
        let idle = texts(&frame(None, 0.0));
        // The gradient strip sits left of the column's right edge, mid-height.
        let over_bar = egui::pos2(400.0 - 20.0, 150.0);
        let mut hovered = Vec::new();
        for i in 1..6 {
            hovered = texts(&frame(Some(over_bar), f64::from(i) * 0.5));
        }
        assert!(
            hovered.iter().any(|t| !idle.contains(t)),
            "no value tooltip: idle {idle:?}, hovered {hovered:?}"
        );
    }

    #[test]
    fn interactive_colorbar_renders_and_reserves_wider_gutter() {
        let ctx = egui::Context::default();
        let screen = egui::vec2(400.0, 300.0);

        // Static colorbar baseline.
        let mut static_plot = Plot::new(0);
        static_plot.limits = (0.0, 10.0, 0.0, 10.0);
        static_plot.colormap = Some(crate::core::colormap::Colormap::viridis(0.0, 1.0));
        let (sresp, sarea) = run_frame(&ctx, &mut static_plot, screen_input(screen));
        assert!(sresp.colorbar_dragged_levels.is_none());

        // Interactive colorbar: the same plot but opted in, with a histogram.
        let mut plot = Plot::new(1);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.colormap = Some(crate::core::colormap::Colormap::viridis(0.0, 1.0));
        plot.colorbar_interactive = true;
        plot.colorbar_value_range = Some((0.0, 1.0));
        plot.colorbar_histogram = Some((vec![3, 7, 2], vec![0.0, 0.33, 0.66, 1.0]));
        let (resp, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        // No pointer input this frame -> no drag.
        assert!(resp.colorbar_dragged_levels.is_none());
        // The interactive colorbar claims a wider gutter than the static strip, so
        // the data area is narrower (renders without panicking through the wgpu-
        // less headless path).
        assert!(
            area.right() < sarea.right(),
            "interactive {area:?} vs static {sarea:?}"
        );
    }

    #[test]
    fn context_menu_extension_renders_inside_the_single_builtin_menu() {
        // The plot response carries exactly ONE context-menu registration (the
        // built-in zoom menu); `with_context_menu` entries render inside it. A
        // second `Response::context_menu` on the same response makes egui close
        // the menu in the frame it opens — the high_level_context_menu example
        // regression where right-click showed no menu at all.
        fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, out)),
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(400.0, 300.0);
        let pos = egui::pos2(200.0, 150.0);

        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..screen_input(screen)
            };
            ctx.run_headless(raw, |ui| {
                let mut ext = |ui: &mut Ui| {
                    let _ = ui.button("Custom entry");
                };
                let _ = PlotView::new()
                    .with_context_menu(&mut ext)
                    .show(ui, &mut plot);
            })
        };

        let _ = frame(vec![egui::Event::PointerMoved(pos)]);
        let _ = frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }]);
        // The menu opens on the release (secondary_clicked) frame; its Area
        // does an invisible sizing pass that frame, so assert on the next
        // frame, where the open menu paints normally.
        let _ = frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }]);
        let output = frame(Vec::new());

        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        assert!(
            texts.iter().any(|t| t == "Custom entry"),
            "custom menu entry not rendered; menu texts: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Reset Zoom"),
            "built-in menu item missing; menu texts: {texts:?}"
        );
    }

    /// Frames of a headless `RoiCreate(kind)` plot, with the pointer helpers the
    /// polygon-close tests share.
    fn roi_frame(
        ctx: &egui::Context,
        plot: &mut Plot,
        kind: RoiDrawKind,
        events: Vec<egui::Event>,
    ) -> PlotResponse {
        let raw = egui::RawInput {
            events,
            ..screen_input(egui::vec2(400.0, 300.0))
        };
        let mut out = None;
        let _ = ctx.run_headless(raw, |ui| {
            out = Some(PlotView::new().show_with_interaction(
                ui,
                plot,
                PlotInteractionMode::RoiCreate(kind),
            ));
        });
        out.expect("ui ran")
    }

    fn click_events(pos: Pos2) -> [Vec<egui::Event>; 2] {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        [
            vec![egui::Event::PointerMoved(pos), button(true)],
            vec![button(false)],
        ]
    }

    #[test]
    fn close_the_polygon_action_finishes_the_polygon_in_progress() {
        // silx `ClosePolygonInteractionAction` -> `interaction()._validate()`:
        // the polygon in progress finishes at its committed vertices.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let kind = RoiDrawKind::Polygon;
        let _ = roi_frame(&ctx, &mut plot, kind, Vec::new());
        for pos in [
            egui::pos2(100.0, 100.0),
            egui::pos2(250.0, 100.0),
            egui::pos2(250.0, 200.0),
        ] {
            for events in click_events(pos) {
                let _ = roi_frame(&ctx, &mut plot, kind, events);
            }
        }
        let id = roi_frame(&ctx, &mut plot, kind, Vec::new()).response.id;
        ctx.data_mut(|d| d.insert_temp(close_polygon_id(id), true));
        let resp = roi_frame(&ctx, &mut plot, kind, Vec::new());
        assert!(
            resp.draw_events
                .iter()
                .any(|e| matches!(e, interaction::DrawEvent::Finished { .. })),
            "{:?}",
            resp.draw_events
        );
        assert!(resp.roi_created.is_some(), "the polygon became a ROI");
        assert!(
            !resp.roi_session_finished,
            "closing is not the Enter `quit()`"
        );
    }

    #[test]
    fn context_menu_offers_close_the_polygon_only_in_polygon_draw_mode() {
        fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, out)),
                _ => {}
            }
        }
        for (kind, expected) in [(RoiDrawKind::Polygon, true), (RoiDrawKind::Rect, false)] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let pos = egui::pos2(200.0, 150.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let _ = roi_frame(&ctx, &mut plot, kind, vec![egui::Event::PointerMoved(pos)]);
            let _ = roi_frame(&ctx, &mut plot, kind, vec![button(true)]);
            let _ = roi_frame(&ctx, &mut plot, kind, vec![button(false)]);
            let raw = screen_input(egui::vec2(400.0, 300.0));
            let output = ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show_with_interaction(
                    ui,
                    &mut plot,
                    PlotInteractionMode::RoiCreate(kind),
                );
            });
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                collect_texts(&clipped.shape, &mut texts);
            }
            assert!(texts.iter().any(|t| t == "Zoom Back"), "{texts:?}");
            assert_eq!(
                texts.iter().any(|t| t == "Close the polygon"),
                expected,
                "{kind:?}: {texts:?}"
            );
        }
    }

    /// Where the text `label` was painted.
    fn text_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<Pos2> {
        fn find(shape: &egui::Shape, label: &str) -> Option<Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        shapes.iter().find_map(|c| find(&c.shape, label))
    }

    /// silx `removeRoi` of the ROI being drawn restarts the draw (`_restart`).
    #[test]
    fn removing_the_roi_being_drawn_restarts_the_draw() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let kind = RoiDrawKind::Polygon;
        let _ = roi_frame(&ctx, &mut plot, kind, Vec::new());
        for pos in [egui::pos2(100.0, 100.0), egui::pos2(250.0, 100.0)] {
            for events in click_events(pos) {
                let _ = roi_frame(&ctx, &mut plot, kind, events);
            }
        }
        plot.remove_roi(plot.drawn_roi().expect("a polygon in progress"));
        for events in click_events(egui::pos2(250.0, 200.0)) {
            let _ = roi_frame(&ctx, &mut plot, kind, events);
        }
        let moved = egui::Event::PointerMoved(egui::pos2(150.0, 200.0));
        let _ = roi_frame(&ctx, &mut plot, kind, vec![moved]);
        let index = plot.drawn_roi().expect("a new polygon");
        let crate::core::roi::Roi::Polygon { vertices } = &plot.rois[index].roi else {
            panic!("{:?}", plot.rois[index].roi);
        };
        assert_eq!(vertices.len(), 2, "{vertices:?}");
    }

    #[test]
    fn leaving_the_roi_mode_removes_the_roi_being_drawn() {
        for next in [
            PlotInteractionMode::Zoom,
            PlotInteractionMode::RoiCreate(RoiDrawKind::Rect),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let kind = RoiDrawKind::Polygon;
            let _ = roi_frame(&ctx, &mut plot, kind, Vec::new());
            for pos in [egui::pos2(100.0, 100.0), egui::pos2(250.0, 100.0)] {
                for events in click_events(pos) {
                    let _ = roi_frame(&ctx, &mut plot, kind, events);
                }
            }
            assert_eq!(plot.drawn_roi(), Some(0));
            let screen = screen_input(egui::vec2(400.0, 300.0));
            let (resp, _) = run_mode_frame(&ctx, &mut plot, next, screen);
            let removal = resp.roi_cancelled.map(|r| (r.index, r.was_current));
            assert_eq!(removal, Some((0, false)), "{next:?}");
            assert!(plot.rois.is_empty(), "{next:?}");
        }
    }

    /// silx adds `ClosePolygonInteractionAction` to the default menu in any
    /// polygon draw mode (`contextMenuEvent`, PlotWidget.py:686-692).
    #[test]
    fn context_menu_closes_the_polygon_of_a_draw_mode() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut draw = interaction::DrawState::new(interaction::DrawMode::Polygon);
        let screen = egui::vec2(400.0, 300.0);
        let mut frame = |raw| {
            let mut events = Vec::new();
            let output = ctx.run_headless(raw, |ui| {
                let view = PlotView::new();
                let r = view.show_with_draw(ui, &mut plot, &mut draw, Default::default());
                events = r.plot.draw_events;
            });
            (events, output.shapes)
        };
        let _ = frame(screen_input(screen));
        for pos in [
            egui::pos2(100.0, 80.0),
            egui::pos2(250.0, 80.0),
            egui::pos2(250.0, 180.0),
        ] {
            let _ = frame(press_at(screen, pos));
            let _ = frame(release_at(screen, pos));
        }
        let right = egui::PointerButton::Secondary;
        let at = egui::pos2(150.0, 150.0);
        let _ = frame(press_button_at(screen, at, right));
        let _ = frame(release_button_at(screen, at, right));
        let (_, shapes) = frame(screen_input(screen));
        let entry = text_center(&shapes, "Close the polygon").expect("the menu entry");

        let _ = frame(press_at(screen, entry));
        let (events, _) = frame(release_at(screen, entry));
        let finished = events
            .iter()
            .any(|e| matches!(e, interaction::DrawEvent::Finished { .. }));
        assert!(finished, "{events:?}");
    }

    /// Right-click `at` data `(x, y)` and return the open menu's frame.
    fn roi_context_menu(
        ctx: &egui::Context,
        plot: &mut Plot,
        at: (f64, f64),
        offset: egui::Vec2,
    ) -> Vec<egui::epaint::ClippedShape> {
        let screen = egui::vec2(400.0, 300.0);
        let mut transform = None;
        let mut frame = |plot: &mut Plot, raw| {
            ctx.run_headless(raw, |ui| {
                transform = Some(PlotView::new().show(ui, plot).transform);
            })
            .shapes
        };
        let _ = frame(plot, screen_input(screen));
        let _ = frame(plot, screen_input(screen));
        let view = transform.expect("ui ran");
        let pos = view.data_to_pixel(at.0, at.1) + offset;
        let right = egui::PointerButton::Secondary;
        let frame = |plot: &mut Plot, raw| {
            ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show(ui, plot);
            })
            .shapes
        };
        let _ = frame(plot, press_button_at(screen, pos, right));
        let _ = frame(plot, release_button_at(screen, pos, right));
        frame(plot, screen_input(screen))
    }

    /// silx `_feedContextMenu` (tools/roi.py:598-606): the ROI entries are the
    /// current ROI's, offered where it is editable and under the cursor, by a
    /// handle or its `contains`; there is no entry to make a ROI current.
    #[test]
    fn the_context_menu_offers_only_the_current_roi_under_the_cursor() {
        let rect = |x| {
            let mut roi = ManagedRoi::new(crate::core::roi::Roi::Rect { x, y: (2.0, 8.0) });
            roi.editable = true;
            roi.selectable = true;
            roi
        };
        let on_handle = egui::vec2(-3.0, 0.0);
        for (current, editable, at, offset, offered) in [
            (Some(0), true, (2.0, 5.0), egui::Vec2::ZERO, true),
            (Some(0), true, (5.0, 5.0), egui::Vec2::ZERO, false),
            (Some(0), true, (7.0, 5.0), egui::Vec2::ZERO, false),
            (Some(0), true, (1.0, 8.0), on_handle, true),
            (Some(0), false, (2.0, 5.0), egui::Vec2::ZERO, false),
            (None, true, (2.0, 5.0), egui::Vec2::ZERO, false),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut first = rect((1.0, 4.0));
            first.editable = editable;
            plot.add_roi(first);
            plot.add_roi(rect((6.0, 9.0)));
            plot.set_current_roi(current);
            let shapes = roi_context_menu(&ctx, &mut plot, at, offset);
            let case = format!("{current:?} editable={editable} at {at:?}");
            assert!(text_center(&shapes, "Reset Zoom").is_some(), "{case}");
            assert_eq!(text_center(&shapes, "Remove").is_some(), offered, "{case}");
            assert_eq!(text_center(&shapes, "Make current"), None, "{case}");
        }
    }

    /// The open menu keeps its ROI when an earlier one is removed under it.
    #[test]
    fn the_context_menu_keeps_its_roi_across_a_removal() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        for (name, x) in [("first", (1.0, 4.0)), ("second", (6.0, 9.0))] {
            let mut roi = ManagedRoi::new(crate::core::roi::Roi::Rect { x, y: (2.0, 8.0) });
            roi.editable = true;
            roi.name = name.to_owned();
            plot.add_roi(roi);
        }
        plot.set_current_roi(Some(1));
        let shapes = roi_context_menu(&ctx, &mut plot, (7.0, 5.0), egui::Vec2::ZERO);
        assert!(text_center(&shapes, "second").is_some());
        plot.remove_roi(0);
        let shapes = ctx
            .run_headless(screen_input(egui::vec2(400.0, 300.0)), |ui| {
                let _ = PlotView::new().show(ui, &mut plot);
            })
            .shapes;
        assert!(text_center(&shapes, "second").is_some(), "same ROI");
        assert!(text_center(&shapes, "Remove").is_some());
    }

    /// The ROI title of the context menu is text no pointer can select.
    #[test]
    fn the_context_menu_roi_title_is_not_selectable() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut roi = ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (0.0, 10.0),
            y: (0.0, 10.0),
        });
        roi.editable = true;
        roi.name = "the title".to_owned();
        plot.add_roi(roi);
        plot.set_current_roi(Some(0));
        let screen = egui::vec2(400.0, 300.0);
        let mut frame = |raw| {
            ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show(ui, &mut plot);
            })
        };
        let right = egui::PointerButton::Secondary;
        let at = egui::pos2(200.0, 150.0);
        let _ = frame(screen_input(screen));
        let _ = frame(press_button_at(screen, at, right));
        let _ = frame(release_button_at(screen, at, right));
        let open = frame(screen_input(screen));
        let title = text_center(&open.shapes, "the title").expect("the menu title");

        let _ = frame(move_to(screen, title));
        let hovered = frame(screen_input(screen));
        assert_eq!(
            hovered.platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    /// silx `createMenuForInteractionMode` lists the modes of this ROI, which
    /// `setAvailableInteractionModes` restricts, not every mode of its kind.
    #[test]
    fn the_context_menu_lists_only_the_roi_s_available_interaction_modes() {
        use crate::core::roi::RoiInteractionMode;
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut roi = ManagedRoi::new(crate::core::roi::Roi::Band {
            begin: (0.0, 5.0),
            end: (10.0, 5.0),
            width: 4.0,
        });
        roi.editable = true;
        assert!(roi.set_available_interaction_modes(&[RoiInteractionMode::BandUnbounded]));
        plot.add_roi(roi);
        plot.set_current_roi(Some(0));
        let screen = egui::vec2(400.0, 300.0);
        let mut frame = |raw| {
            ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show(ui, &mut plot);
            })
        };
        let right = egui::PointerButton::Secondary;
        let left = egui::PointerButton::Primary;
        let at = egui::pos2(200.0, 150.0);
        let _ = frame(screen_input(screen));
        let _ = frame(press_button_at(screen, at, right));
        let _ = frame(release_button_at(screen, at, right));
        let open = frame(screen_input(screen));
        let submenu = open
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("Interaction mode") => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("the submenu button");
        let _ = frame(move_to(screen, submenu));
        let _ = frame(press_button_at(screen, submenu, left));
        let _ = frame(release_button_at(screen, submenu, left));
        let _ = frame(screen_input(screen));
        let listed = frame(screen_input(screen));
        let unbounded = RoiInteractionMode::BandUnbounded.label();
        let bounded = RoiInteractionMode::BandBounded.label();
        assert!(text_center(&listed.shapes, unbounded).is_some());
        assert!(text_center(&listed.shapes, bounded).is_none());
    }

    /// silx re-sends the pointer position when the context menu hides
    /// (`aboutToHide` -> `__simulateMouseMove`, PlotWidget.py:683, 3886-3895).
    #[test]
    fn closing_the_context_menu_reports_the_pointer_again() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(400.0, 300.0);
        let mut frame = |raw| {
            let mut event = None;
            let _ = ctx.run_headless(raw, |ui| {
                event = PlotView::new().show(ui, &mut plot).pointer_event;
            });
            event
        };
        let right = egui::PointerButton::Secondary;
        let at = egui::pos2(150.0, 150.0);
        let _ = frame(screen_input(screen));
        let _ = frame(press_button_at(screen, at, right));
        let _ = frame(release_button_at(screen, at, right));
        assert_eq!(frame(screen_input(screen)), None);

        let event = frame(key_press(screen, egui::Key::Escape));
        assert!(
            matches!(event, Some(interaction::PlotPointerEvent::Moved { pixel, .. })
                if pixel == (at.x, at.y)),
            "{event:?}"
        );
        assert_eq!(frame(screen_input(screen)), None);
    }

    /// Run a headless frame with `show_with_draw`, returning the [`DrawResponse`]
    /// and the data area.
    fn run_draw_frame(
        ctx: &egui::Context,
        plot: &mut Plot,
        draw: &mut interaction::DrawState,
        raw: egui::RawInput,
    ) -> (DrawResponse, Rect) {
        let mut captured: Option<(DrawResponse, Rect)> = None;
        let _ = ctx.run_headless(raw, |ui| {
            let resp = PlotView::new().show_with_draw(
                ui,
                plot,
                draw,
                interaction::SelectionStyle::default(),
            );
            let area = resp.plot.transform.area;
            captured = Some((resp, area));
        });
        captured.expect("ui ran")
    }

    fn screen_input(screen: egui::Vec2) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
            ..Default::default()
        }
    }

    /// The ink of a painted text, rotated as it was painted.
    fn ink_rect(t: &egui::epaint::TextShape) -> Rect {
        let rot = egui::emath::Rot2::from_angle(t.angle);
        let mut ink = Rect::NOTHING;
        for row in &t.galley.rows {
            for g in row.row.glyphs.iter().filter(|g| !g.uv_rect.is_nothing()) {
                let glyph = Rect::from_min_size(
                    row.pos + g.pos.to_vec2() + g.uv_rect.offset,
                    g.uv_rect.size,
                );
                for corner in [
                    glyph.left_top(),
                    glyph.right_top(),
                    glyph.left_bottom(),
                    glyph.right_bottom(),
                ] {
                    ink.extend_with(t.pos + rot * corner.to_vec2());
                }
            }
        }
        ink
    }

    /// Each axis title clears its tick labels and stays inside the plot,
    /// linear or log, from 1 to 1e12 and negative, wherever silx's margin is
    /// too narrow for both: the left and the right y axes and the x axis.
    /// What the tick labels leave out (silx's order&offset text) sits where
    /// silx draws it: right-aligned below the x axis' right end, above the
    /// y axis' top-left and the y2 axis' top-right, and above each extra
    /// axis' spine, outward. Log axes keep their `1e+NN` labels and draw none.
    #[test]
    fn each_axis_draws_its_multiplier_and_offset_where_silx_does() {
        use crate::core::transform::{AxisSide, Scale};
        type Case = (
            (f64, f64),
            (f64, f64),
            Option<&'static str>,
            Option<&'static str>,
            Option<&'static str>,
        );
        let x9 = Some("×109");
        let x12 = Some("×1012");
        let x6 = Some("×106");
        let cases: [Case; 6] = [
            ((0.0, 10.0), (0.0, 1.0), None, None, None),
            ((0.0, 10.0), (0.0, 1.2e6), None, x6, x6),
            ((0.0, 1e9), (0.0, 1e12), x9, x12, x12),
            ((0.0, 10.0), (-1e12, -1e9), None, x12, x12),
            (
                (0.0, 10.0),
                (0.0, 3e-9),
                None,
                Some("×10\u{2212}9"),
                Some("×10\u{2212}9"),
            ),
            ((0.0, 10.0), (1e6, 1e6 + 10.0), None, Some("+106"), x6),
        ];
        let screen = egui::vec2(615.0, 470.0);
        let font_px = 10.0 * 96.0 / 72.0;
        for ((xlo, xhi), (lo, hi), want_x, want_y, want_y2) in cases {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (xlo, xhi, lo, hi);
            plot.y2 = (lo, 3.0 * hi);
            plot.set_right_axis(true);
            run_frame(&ctx, &mut plot, screen_input(screen));
            let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
            let offsets = chrome::painted_offsets(&ctx);
            let case = format!("x {xlo}..{xhi}, y {lo}..{hi}: {offsets:?}");
            let above = (area.top() - 4.5 - font_px / 2.0).trunc();
            let wanted = [
                (
                    want_x,
                    egui::pos2(
                        (area.right() + 0.5).trunc(),
                        (area.bottom() + 0.5 + 1.2 * font_px).trunc(),
                    ),
                ),
                (want_y, egui::pos2((area.left() - 0.5).trunc(), above)),
                (want_y2, egui::pos2((area.right() + 0.5).trunc(), above)),
            ];
            let corners = [
                |r: &Rect| r.right_top(),
                |r: &Rect| r.right_bottom(),
                |r: &Rect| r.left_bottom(),
            ];
            for ((want, at), corner) in wanted.iter().zip(corners) {
                if let Some(text) = want {
                    assert!(
                        offsets.iter().any(|(t, r)| t == text && corner(r) == *at),
                        "{case}: {text} at {at:?}"
                    );
                }
            }
            let count = wanted.iter().filter(|(w, _)| w.is_some()).count();
            assert_eq!(offsets.len(), count, "{case}");
        }

        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (1.0, 1e9, 1.0, 1e12);
        plot.y2 = (1.0, 1e12);
        plot.set_right_axis(true);
        plot.set_x_scale(Scale::Log10);
        plot.set_y_scale(Scale::Log10);
        run_frame(&ctx, &mut plot, screen_input(screen));
        run_frame(&ctx, &mut plot, screen_input(screen));
        assert!(chrome::painted_offsets(&ctx).is_empty(), "log axes");
        let texts = chrome::painted_texts(&ctx);
        assert!(
            texts.iter().any(|t| t.galley.text() == "1e+12"),
            "log labels"
        );

        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 1.0);
        let right = plot.add_extra_axis(AxisSide::Right);
        let left = plot.add_extra_axis(AxisSide::Left);
        plot.extra_axis_mut(right).unwrap().range = Some((0.0, 1e9));
        plot.extra_axis_mut(left).unwrap().range = Some((-5e-10, -1e-10));
        run_frame(&ctx, &mut plot, screen_input(screen));
        let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let offsets = chrome::painted_offsets(&ctx);
        let above = (area.top() - 4.5 - font_px / 2.0).trunc();
        let found = |text: &str| {
            offsets
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("{text} in {offsets:?}"))
                .1
        };
        let (r, l) = (found("×109"), found("×10\u{2212}10"));
        assert_eq!(r.bottom(), above, "right extra axis");
        assert_eq!(l.bottom(), above, "left extra axis");
        // The first right extra axis has its spine on the frame line, the
        // first left one stacks past the y axis' labels.
        assert_eq!(r.left(), (area.right() + 0.5).trunc(), "right extra axis");
        let y_labels: Vec<Rect> = chrome::painted_texts(&ctx)
            .iter()
            .filter(|t| ["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"].contains(&t.galley.text()))
            .map(ink_rect)
            .filter(|r| r.right() < area.left())
            .collect();
        assert_eq!(y_labels.len(), 6, "y labels");
        for y in y_labels {
            assert!(l.right() < y.left(), "left extra axis {l:?} over {y:?}");
        }
    }

    #[test]
    fn axis_titles_clear_their_tick_labels_at_any_magnitude() {
        use crate::core::transform::Scale;
        let linear = [
            (0.0, 1.0),
            (0.0, 1e3),
            (0.0, 1.2e6),
            (0.0, 1e9),
            (0.0, 1e12),
            (-1e6, 1e6),
            (-1e12, -1e9),
            (-0.0002, 0.0001),
            (1e6, 1e6 + 10.0),
        ];
        let log = [(1.0, 1e12), (1e-6, 1.0)];
        let cases = linear
            .iter()
            .map(|&r| (r, Scale::Linear))
            .chain(log.iter().map(|&r| (r, Scale::Log10)));
        let titles = ["Photon energy at the sample (eV)", "Counts", "Derivative"];
        for screen in [
            egui::vec2(615.0, 470.0),
            egui::vec2(400.0, 300.0),
            egui::vec2(615.0, 200.0),
        ] {
            for ((lo, hi), scale) in cases.clone() {
                let ctx = egui::Context::default();
                let mut plot = Plot::new(0);
                plot.limits = (lo, hi, lo, hi);
                plot.y2 = (lo, 3.0 * hi);
                plot.set_right_axis(true);
                plot.set_x_scale(scale);
                plot.set_y_scale(scale);
                plot.x_label = Some(titles[0].into());
                plot.y_label = Some(titles[1].into());
                plot.y2_label = Some(titles[2].into());
                // The bundled font registers on the first pass.
                run_frame(&ctx, &mut plot, screen_input(screen));
                let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
                let texts = chrome::painted_texts(&ctx);
                let screen_rect = Rect::from_min_size(Pos2::ZERO, screen);
                let ink = |text: &str| {
                    let t = texts.iter().find(|t| t.galley.text() == text);
                    ink_rect(t.unwrap_or_else(|| panic!("{text} drawn")))
                };
                let labels: Vec<Rect> = texts
                    .iter()
                    .filter(|t| !titles.contains(&t.galley.text()))
                    .map(ink_rect)
                    .collect();
                let side = |title: &str, beside: &dyn Fn(&Rect) -> bool| {
                    let at = ink(title);
                    let case = format!("{title} at {screen:?}, {lo}..{hi} {scale:?}");
                    assert!(screen_rect.contains_rect(at), "{case}: {at:?} outside");
                    let mine: Vec<&Rect> = labels.iter().filter(|r| beside(r)).collect();
                    assert!(!mine.is_empty(), "{case}: no tick labels");
                    for l in mine {
                        assert!(!at.intersects(*l), "{case}: {at:?} over {l:?}");
                    }
                    for (text, o) in chrome::painted_offsets(&ctx) {
                        assert!(!at.intersects(o), "{case}: {at:?} over {text} {o:?}");
                    }
                };
                side(titles[0], &|r| r.top() > area.bottom());
                side(titles[1], &|r| r.right() < area.left());
                side(titles[2], &|r| r.left() > area.right());
            }
        }
    }

    /// Extra axes stack outward past the text of the axis before them: on the
    /// left past the y axis, on the right past the y2 axis or from the frame
    /// without one. Whatever their labels, titles and offset texts, nothing
    /// beside the data area runs into anything else, and the gutters grow to
    /// hold it all on screen. A y title longer than the data area is high
    /// stays clear of the offset text above its labels.
    #[test]
    fn extra_axes_stack_past_the_text_of_the_axes_before_them() {
        use crate::core::transform::AxisSide;
        let extras = [
            (AxisSide::Left, (0.0, 1e12), Some("Flux")),
            (AxisSide::Right, (-0.00025, 0.0001), Some("Drift")),
            (AxisSide::Left, (1e6, 1e6 + 10.0), None),
            (AxisSide::Right, (0.0, 1000.0), Some("Pressure (mbar)")),
        ];
        // Taller than the data area, shorter than the titles' elision.
        let (y_long, y2_long) = (
            "Counts per second at the detector behind the sample",
            "Derivative per second at the detector, behind it",
        );
        for (screen, y2, wide) in [
            (egui::vec2(900.0, 500.0), true, false),
            (egui::vec2(900.0, 500.0), false, false),
            (egui::vec2(700.0, 400.0), true, false),
            (egui::vec2(700.0, 400.0), true, true),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            // Wide: an offset text wider than the labels under a long title.
            plot.limits = if wide {
                (0.0, 10.0, 1e9, 1e9 + 10.0)
            } else {
                (0.0, 10.0, -1e9, 1e9)
            };
            plot.y2 = (1e6, 1e6 + 10.0);
            plot.set_right_axis(y2);
            plot.y_label = Some(if wide { y_long.into() } else { "Counts".into() });
            plot.y2_label = Some(if wide {
                y2_long.into()
            } else {
                "Derivative".into()
            });
            for (side, range, label) in extras {
                let i = plot.add_extra_axis(side);
                let ax = plot.extra_axis_mut(i).expect("added");
                ax.range = Some(range);
                ax.label = label.map(Into::into);
            }
            run_frame(&ctx, &mut plot, screen_input(screen));
            let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
            let case = format!("{screen:?} y2 {y2} wide {wide}");
            let texts = chrome::painted_texts(&ctx);
            for title in ["Counts", "Flux", "Drift", "Pressure (mbar)"] {
                assert!(
                    texts.iter().any(|t| t.galley.text().starts_with(title)),
                    "{case}: {title} drawn"
                );
            }
            let mut beside: Vec<(String, Rect)> = texts
                .iter()
                .map(|t| (t.galley.text().to_owned(), ink_rect(t)))
                .filter(|(_, r)| r.right() < area.left() || r.left() > area.right())
                .collect();
            beside.extend(chrome::painted_offsets(&ctx));
            let screen_rect = Rect::from_min_size(Pos2::ZERO, screen);
            for (i, (a, at)) in beside.iter().enumerate() {
                assert!(screen_rect.contains_rect(*at), "{case}: {a} {at:?} outside");
                for (b, bt) in &beside[i + 1..] {
                    assert!(!at.intersects(*bt), "{case}: {a} {at:?} over {b} {bt:?}");
                }
            }
        }
    }

    /// silx `GLPlotFrame` margins are `int(ratio * size)` with the default ratios
    /// (left, top, right, bottom) = (0.15, 0.1, 0.1, 0.15): one rule, no fixed
    /// pixel gutters, and a title or axis label does not move the data area.
    #[test]
    fn data_area_is_the_default_margin_ratios_of_the_plot_rect() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 100.0, 0.0, 100.0);
        let screen = egui::vec2(615.0, 470.0);
        let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        assert_eq!(
            area,
            Rect::from_min_max(egui::pos2(92.0, 47.0), egui::pos2(554.0, 400.0))
        );
        plot.title = Some("t".into());
        plot.x_label = Some("x".into());
        plot.y_label = Some("y".into());
        let (_, labelled) = run_frame(&ctx, &mut plot, screen_input(screen));
        assert_eq!(labelled, area);
    }

    #[test]
    fn wheel_zoom_suppressed_after_reset_until_scroll_settles() {
        // Regression: a right-click "Reset Zoom" (or Zoom Back) restores the view
        // while the pointer sits over the data area. On macOS the trackpad/Magic
        // Mouse keeps sending momentum scroll for ~1 s after the gesture, which
        // the wheel-zoom handler would otherwise apply, re-zooming the just-reset
        // view. `reset_scroll_guard` swallows that decaying momentum until the
        // scroll settles to zero, then a fresh gesture zooms normally again.
        //
        // Boundaries exercised: (armed, scroll != 0) -> no zoom; (armed, scroll
        // == 0) -> disarm; (disarmed, scroll != 0) -> zoom.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);

        // Frame 0: discover the data area and park the pointer at its center so
        // every later frame reports a hover there.
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let c = area.center();
        let mut warm = screen_input(screen);
        warm.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(&ctx, &mut plot, warm);

        // A `Point`-unit wheel event with |delta| < 8 lands in `smooth_scroll_delta`
        // that same frame (egui `WheelState::on_wheel_event`), so each such frame
        // has a non-zero scroll — the momentum condition.
        let wheel_at = |dy: f32| {
            let mut f = screen_input(screen);
            f.events.push(egui::Event::PointerMoved(c));
            f.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::default(),
                source: egui::MouseWheelSource::Wheel,
            });
            f
        };

        // A view reset armed the guard while momentum is still in flight.
        let restored = (0.0, 10.0, 0.0, 10.0);
        plot.limits = restored;
        plot.reset_scroll_guard = true;

        // Momentum frame (scroll != 0): swallowed. View stays put; guard stays armed.
        let _ = run_frame(&ctx, &mut plot, wheel_at(7.0));
        assert_eq!(
            plot.limits, restored,
            "momentum must not re-zoom the reset view"
        );
        assert!(
            plot.reset_scroll_guard,
            "guard stays armed while scroll is non-zero"
        );

        // Settle frame (no wheel event -> scroll == 0): guard disarms, view unchanged.
        let mut park = screen_input(screen);
        park.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(&ctx, &mut plot, park);
        assert_eq!(plot.limits, restored, "settling does not change the view");
        assert!(
            !plot.reset_scroll_guard,
            "guard disarms once the scroll settles to zero"
        );

        // Fresh, intentional gesture (scroll != 0, guard cleared): zooms normally.
        // Same input as the swallowed momentum frame, proving the guard — not the
        // input — was what suppressed the earlier zoom.
        let _ = run_frame(&ctx, &mut plot, wheel_at(7.0));
        assert_ne!(
            plot.limits, restored,
            "a fresh scroll after settling zooms again"
        );
    }

    #[test]
    fn scroll_zoom_disabled_ignores_the_wheel() {
        // `scroll_zoom = false` skips the wheel handler entirely: a wheel event
        // over the data area leaves the view untouched. The same event with the
        // default `scroll_zoom = true` zooms, proving the flag — not the input —
        // is what suppressed it.
        let ctx = egui::Context::default();
        let screen = egui::vec2(200.0, 200.0);
        let start = (0.0, 10.0, 0.0, 10.0);

        let wheel_frame = |ctx: &egui::Context, plot: &mut Plot, c: Pos2| {
            let mut f = screen_input(screen);
            f.events.push(egui::Event::PointerMoved(c));
            f.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 7.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::default(),
                source: egui::MouseWheelSource::Wheel,
            });
            run_frame(ctx, plot, f)
        };

        // Disabled: the wheel does nothing.
        let mut off = Plot::new(0);
        off.limits = start;
        off.scroll_zoom = false;
        let (_r0, area) = run_frame(&ctx, &mut off, screen_input(screen));
        let c = area.center();
        // Warm-up frame parks the pointer so the next frame reports a hover there.
        let mut warm = screen_input(screen);
        warm.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(&ctx, &mut off, warm);
        let _ = wheel_frame(&ctx, &mut off, c);
        assert_eq!(
            off.limits, start,
            "wheel must not zoom when scroll_zoom is disabled"
        );

        // Enabled (default): the identical wheel event zooms.
        let mut on = Plot::new(0);
        on.limits = start;
        let (_r1, area) = run_frame(&ctx, &mut on, screen_input(screen));
        let c = area.center();
        let mut warm = screen_input(screen);
        warm.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(&ctx, &mut on, warm);
        let _ = wheel_frame(&ctx, &mut on, c);
        assert_ne!(
            on.limits, start,
            "wheel zooms normally when scroll_zoom is enabled"
        );
    }

    #[test]
    fn wheel_zoom_scales_y2_with_left_axes() {
        // silx `applyZoomToPlot` scales the right (y2) axis in the same wheel
        // gesture, about the wheel centre mapped through the right axis
        // (_utils/panzoom.py:132-176). The y2 span must shrink by the same
        // ratio as the left Y span.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let c = area.center();
        let mut warm = screen_input(screen);
        warm.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(&ctx, &mut plot, warm);

        let mut f = screen_input(screen);
        f.events.push(egui::Event::PointerMoved(c));
        f.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 7.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Wheel,
        });
        let _ = run_frame(&ctx, &mut plot, f);

        let (_, _, y0, y1) = plot.limits;
        let (a, b) = plot.y2;
        assert_ne!((a, b), (0.0, 100.0), "wheel zoom must scale y2");
        // Same shrink ratio on both Y axes (the zoom factor is axis-agnostic).
        let ratio_left = (y1 - y0) / 10.0;
        let ratio_y2 = (b - a) / 100.0;
        assert!(
            (ratio_left - ratio_y2).abs() <= 1e-9,
            "left {ratio_left} vs y2 {ratio_y2}"
        );
        assert!(ratio_left < 1.0, "scroll up zooms in");
    }

    /// One warm-up frame + one wheel frame over the data-area centre.
    /// Returns nothing; the caller inspects `plot` afterwards.
    fn drive_wheel_at_centre(ctx: &egui::Context, plot: &mut Plot, scroll_y: f32) {
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_frame(ctx, plot, screen_input(screen));
        let c = area.center();
        let mut warm = screen_input(screen);
        warm.events.push(egui::Event::PointerMoved(c));
        let _ = run_frame(ctx, plot, warm);
        let mut f = screen_input(screen);
        f.events.push(egui::Event::PointerMoved(c));
        f.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, scroll_y),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Wheel,
        });
        let _ = run_frame(ctx, plot, f);
    }

    #[test]
    fn wheel_zoom_works_with_shift_alt_and_ctrl_held() {
        // silx reads `angleDelta().y()`, or `.x()` when the platform moved the
        // delta there (BackendOpenGL.py:325-332); egui moves or consumes it
        // under these modifiers.
        use egui::Modifiers;
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        for (modifiers, x_zooms, y_zooms) in [
            (Modifiers::SHIFT, false, true),
            (Modifiers::ALT, true, false),
            (ctrl, true, true),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let screen = egui::vec2(200.0, 200.0);
            let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
            let mut warm = screen_input(screen);
            warm.events.push(egui::Event::PointerMoved(area.center()));
            let _ = run_frame(&ctx, &mut plot, warm);

            let mut f = screen_input(screen);
            f.events.push(egui::Event::ModifiersChanged(modifiers));
            f.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 7.0),
                phase: egui::TouchPhase::Move,
                modifiers,
                source: egui::MouseWheelSource::Wheel,
            });
            let _ = run_frame(&ctx, &mut plot, f);

            let (x0, x1, y0, y1) = plot.limits;
            assert_eq!(x1 - x0 < 10.0, x_zooms, "{modifiers:?} x {x0} {x1}");
            assert_eq!(y1 - y0 < 10.0, y_zooms, "{modifiers:?} y {y0} {y1}");
        }
    }

    #[test]
    fn wheel_zoom_does_not_push_limits_history() {
        // silx pushes to the limits history only from `Zoom._zoom` (the
        // box-zoom commit, PlotInteraction.py:475-478) — never from the wheel
        // path, where a per-frame push would turn one smooth-scroll flick
        // into dozens of Zoom Back steps.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        drive_wheel_at_centre(&ctx, &mut plot, 7.0);
        assert_ne!(plot.limits, (0.0, 10.0, 0.0, 10.0), "the wheel zoomed");
        assert_eq!(plot.limits_history_len(), 0, "but pushed no history");
    }

    #[test]
    fn wheel_zoom_honours_zoom_enabled_axes() {
        // silx `_onWheel` uses the per-axis zoom flags when keep-aspect is
        // off (PlotInteraction.py:1894-1913): with Y disabled the wheel
        // zooms X only, and the left-Y and y2 ranges stay put.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, false, false));
        drive_wheel_at_centre(&ctx, &mut plot, 7.0);
        let (x0, x1, y0, y1) = plot.limits;
        assert!(x1 - x0 < 10.0, "X zooms: {:?}", plot.limits);
        assert_eq!((y0, y1), (0.0, 10.0), "disabled Y keeps its range");
        assert_eq!(plot.y2, (0.0, 100.0), "y2 flag is off too");
    }

    #[test]
    fn wheel_zoom_y2_flag_is_independent_of_the_left_y_flag() {
        // silx `applyZoomToPlot` gates `yaxis` and `y2axis` separately.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, false, true));
        drive_wheel_at_centre(&ctx, &mut plot, 7.0);
        let (_, _, y0, y1) = plot.limits;
        assert_eq!((y0, y1), (0.0, 10.0), "left Y off keeps its range");
        let (lo, hi) = plot.y2;
        assert!(hi - lo < 100.0, "y2 on zooms: {:?}", plot.y2);

        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, true, false));
        drive_wheel_at_centre(&ctx, &mut plot, 7.0);
        let (_, _, y0, y1) = plot.limits;
        assert!(y1 - y0 < 10.0, "left Y on zooms: {:?}", plot.limits);
        assert_eq!(plot.y2, (0.0, 100.0), "y2 off keeps its range");
    }

    #[test]
    fn wheel_zoom_with_all_axes_disabled_does_nothing() {
        // silx `_onWheel` returns before zooming (and before any history
        // push) when every axis is disabled for zoom.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(false, false, false));
        drive_wheel_at_centre(&ctx, &mut plot, 7.0);
        assert_eq!(plot.limits, (0.0, 10.0, 0.0, 10.0));
        assert_eq!(plot.limits_history_len(), 0, "no history push either");
    }

    #[test]
    fn wheel_zoom_keep_aspect_overrides_disabled_axes() {
        // silx `_onWheel`: keep-aspect forces all axes enabled, overriding
        // the per-axis flags entirely.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(false, false, false));
        plot.keep_aspect = true;
        // Strong scroll: keep-aspect widens the base range of one axis to
        // equalise data-units-per-pixel, so the committed span only drops
        // below the original once the zoom factor beats that expansion.
        drive_wheel_at_centre(&ctx, &mut plot, 400.0);
        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            x1 - x0 < 10.0,
            "X zooms under keep-aspect: {:?}",
            plot.limits
        );
        assert!(
            y1 - y0 < 10.0,
            "Y zooms under keep-aspect: {:?}",
            plot.limits
        );
    }

    #[test]
    fn pan_drag_shifts_y2_with_left_axes() {
        // silx `Pan.drag` (PlotInteraction.py:260-335) pans the right (y2)
        // axis in the same gesture: a vertical drag shifts left Y and y2 by
        // the same fraction of their spans.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        let mode = PlotInteractionMode::Pan;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let start = area.center();
        let end = start + egui::vec2(0.0, 30.0); // straight down

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, start));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, end));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, end));

        let (_, _, y0, y1) = plot.limits;
        let (a, b) = plot.y2;
        assert_ne!((a, b), (0.0, 100.0), "drag pan must shift y2");
        // Spans preserved, both axes shifted by the same fraction.
        assert!(
            (b - a - 100.0_f64).abs() <= 1e-9,
            "y2 span preserved: {a} {b}"
        );
        assert!((y1 - y0 - 10.0).abs() <= 1e-9, "left span preserved");
        let frac_left = y0 / 10.0;
        let frac_y2 = a / 100.0;
        assert!(
            (frac_left - frac_y2).abs() <= 1e-9,
            "left {frac_left} vs y2 {frac_y2}"
        );
        assert!(frac_left > 0.0, "downward drag raises the data Y window");
    }

    /// silx `Pan.drag` (PlotInteraction.py:262-300) subtracts data positions
    /// read through the axes, so the grabbed point stays under the pointer
    /// whichever way an axis runs.
    #[test]
    fn pan_drag_keeps_the_grabbed_point_on_inverted_axes() {
        let screen = egui::vec2(200.0, 200.0);
        for (x_inverted, y_inverted) in [(true, false), (false, true), (true, true)] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.y2 = (0.0, 100.0);
            plot.x_inverted = x_inverted;
            plot.y_inverted = y_inverted;
            let mode = PlotInteractionMode::Pan;

            let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let start = area.center();
            let end = start + egui::vec2(20.0, 30.0);
            let (x, y) = plot.transform(area).pixel_to_data(start);
            let (_, y2) = plot.transform_y2(area).pixel_to_data(start);

            let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, start));
            let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, end));
            let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, end));

            let (x_end, y_end) = plot.transform(area).pixel_to_data(end);
            let (_, y2_end) = plot.transform_y2(area).pixel_to_data(end);
            let case = format!("x inverted {x_inverted}, y inverted {y_inverted}");
            assert!((x_end - x).abs() < 1e-6, "{case}: x {x} -> {x_end}");
            assert!((y_end - y).abs() < 1e-6, "{case}: y {y} -> {y_end}");
            assert!((y2_end - y2).abs() < 1e-5, "{case}: y2 {y2} -> {y2_end}");
        }
    }

    fn key_press(screen: egui::Vec2, key: egui::Key) -> egui::RawInput {
        let mut raw = screen_input(screen);
        raw.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        });
        raw
    }

    /// silx takes keyboard focus on a click (`setFocusPolicy(StrongFocus)`,
    /// PlotWidget.py:480), keeps the arrows for itself and re-sends the pointer
    /// position after each pan (`keyPressEvent`, PlotWidget.py:3886-3911).
    #[test]
    fn arrow_keys_pan_a_clicked_plot_and_report_the_pointer_again() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let at = area.center();
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, at));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, at));
        let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));

        for step in 1..=2 {
            let raw = key_press(screen, egui::Key::ArrowRight);
            let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, raw);
            let shift = f64::from(step);
            assert_eq!(plot.limits, (shift, 10.0 + shift, 0.0, 10.0));
            match resp.pointer_event {
                Some(interaction::PlotPointerEvent::Moved { data, .. }) => {
                    assert!((data.0 - (5.0 + shift)).abs() < 1e-6, "{data:?}");
                }
                other => panic!("expected a moved event, got {other:?}"),
            }
        }
    }

    /// silx routes MIDDLE_BTN to `Pan.beginDrag` from `ItemsInteraction`
    /// (`PlotInteraction.py:1365-1367`), which `ZoomAndSelect`, `PanAndSelect`
    /// and `DrawSelectMode` all inherit — so the gesture must pan in *every*
    /// mode, including the modes whose primary drag is spoken for.
    #[test]
    fn middle_drag_pans_in_every_interaction_mode() {
        let screen = egui::vec2(200.0, 200.0);
        for mode in [
            PlotInteractionMode::Zoom,
            PlotInteractionMode::Pan,
            PlotInteractionMode::Select,
            PlotInteractionMode::MaskDraw,
            PlotInteractionMode::RoiCreate(interaction::RoiDrawKind::Rect),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);

            let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let start = area.center();
            let end = start + egui::vec2(20.0, 0.0);

            let _ = run_mode_frame(
                &ctx,
                &mut plot,
                mode,
                press_button_at(screen, start, egui::PointerButton::Middle),
            );
            let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, end));
            let _ = run_mode_frame(
                &ctx,
                &mut plot,
                mode,
                release_button_at(screen, end, egui::PointerButton::Middle),
            );

            let (x0, x1, _, _) = plot.limits;
            assert!(
                (x1 - x0 - 10.0).abs() <= 1e-9,
                "{mode:?}: span preserved: {x0} {x1}"
            );
            assert!(
                x0 < -1e-9,
                "{mode:?}: rightward middle drag must move the X window left, got {x0}"
            );
        }
    }

    #[test]
    fn pan_drag_pushes_no_limits_history() {
        // silx pushes the limits history only from `Zoom._zoom`
        // (PlotInteraction.py:440); `Pan` never does, so Zoom Back after a
        // pan must not step through pan positions.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::Pan;
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let start = area.center();
        let end = start + egui::vec2(20.0, 0.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, start));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, end));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, end));
        assert!(plot.limits.0 < -1e-9, "the pan moved the view");
        assert_eq!(plot.limits_history_len(), 0);
    }

    #[test]
    fn click_emits_clicked_event_with_correct_data_coords() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);

        // Frame 1: discover the data area (no input).
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let click_px = area.center();

        // Frame 2: pointer pressed at the click pixel.
        let mut press = screen_input(screen);
        press.events.push(egui::Event::PointerMoved(click_px));
        press.events.push(egui::Event::PointerButton {
            pos: click_px,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = run_frame(&ctx, &mut plot, press);

        // Frame 3: pointer released at the same pixel -> egui registers a click.
        let mut release = screen_input(screen);
        release.events.push(egui::Event::PointerButton {
            pos: click_px,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let (resp, _area3) = run_frame(&ctx, &mut plot, release);

        let event = resp.pointer_event.expect("a pointer event on click frame");
        match event {
            interaction::PlotPointerEvent::Clicked {
                button,
                data,
                pixel,
            } => {
                assert_eq!(button, interaction::MouseButton::Left);
                // The data coordinate is the transform inverse of the click pixel.
                let expected = resp.transform.pixel_to_data(click_px);
                assert!(
                    (data.0 - expected.0).abs() < 1e-6,
                    "x {data:?} {expected:?}"
                );
                assert!(
                    (data.1 - expected.1).abs() < 1e-6,
                    "y {data:?} {expected:?}"
                );
                // The center of [0,10]x[0,10] is (5, 5).
                assert!((data.0 - 5.0).abs() < 0.5, "x≈5: {}", data.0);
                assert!((data.1 - 5.0).abs() < 0.5, "y≈5: {}", data.1);
                assert!((pixel.0 - click_px.x).abs() < 1e-3);
                assert!((pixel.1 - click_px.y).abs() < 1e-3);
            }
            other => panic!("expected Clicked, got {other:?}"),
        }
    }

    #[test]
    fn bare_move_emits_moved_event() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);

        // Frame 1: discover the data area.
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let p0 = area.center();
        // Frame 2: park the pointer at p0 (establishes hover, no move delta yet).
        let mut f2 = screen_input(screen);
        f2.events.push(egui::Event::PointerMoved(p0));
        let _ = run_frame(&ctx, &mut plot, f2);

        // Frame 3: move the pointer by a few pixels -> bare move event.
        let p1 = p0 + egui::vec2(7.0, -5.0);
        let mut f3 = screen_input(screen);
        f3.events.push(egui::Event::PointerMoved(p1));
        let (resp, _area) = run_frame(&ctx, &mut plot, f3);

        let event = resp.pointer_event.expect("a moved event");
        match event {
            interaction::PlotPointerEvent::Moved {
                button,
                data,
                pixel,
            } => {
                // A bare move (no button held) leaves the button unset.
                assert_eq!(button, None);
                let expected = resp.transform.pixel_to_data(p1);
                assert!(
                    (data.0 - expected.0).abs() < 1e-6,
                    "x {data:?} {expected:?}"
                );
                assert!(
                    (data.1 - expected.1).abs() < 1e-6,
                    "y {data:?} {expected:?}"
                );
                assert!((pixel.0 - p1.x).abs() < 1e-3);
                assert!((pixel.1 - p1.y).abs() < 1e-3);
            }
            other => panic!("expected Moved, got {other:?}"),
        }
    }

    #[test]
    fn move_events_report_the_last_pressed_button() {
        // silx `onMouseMove` reports `_pressedButtons[-1]`, which holds the
        // presses made inside the plot area (PlotWidget.py:3708-3737), whether
        // or not they became a drag.
        use egui::PointerButton::{Primary, Secondary};
        use interaction::MouseButton::{Left, Right};
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let p = area.center();
        let mut frame = |events: Vec<egui::Event>| {
            let mut raw = screen_input(screen);
            raw.events = events;
            run_frame(&ctx, &mut plot, raw).0.pointer_event
        };
        let button = |pos, button, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let _ = frame(vec![egui::Event::PointerMoved(p)]);
        let mut step = |events: Vec<egui::Event>, x: f32| {
            let mut events = events;
            events.push(egui::Event::PointerMoved(p + egui::vec2(x, 0.0)));
            match frame(events) {
                Some(interaction::PlotPointerEvent::Moved { button, .. }) => button,
                other => panic!("expected Moved, got {other:?}"),
            }
        };
        assert_eq!(step(vec![], 1.0), None);
        assert_eq!(step(vec![button(p, Primary, true)], 2.0), Some(Left));
        assert_eq!(step(vec![button(p, Secondary, true)], 3.0), Some(Right));
        // A release away from the press ends without a click.
        let away = p + egui::vec2(40.0, 0.0);
        let events = vec![
            egui::Event::PointerMoved(away),
            button(away, Secondary, false),
        ];
        assert_eq!(step(events, 2.0), Some(Left));
        let events = vec![button(away, Primary, false)];
        assert_eq!(step(events, 1.0), None);
        let margin = egui::pos2(2.0, 2.0);
        assert!(!area.contains(margin));
        let events = vec![
            egui::Event::PointerMoved(margin),
            button(margin, Primary, true),
        ];
        assert_eq!(step(events, 0.0), None);
    }

    /// Press + release `button` at `px` across two frames and return the
    /// [`PlotResponse`] from the release frame (where egui registers the click).
    fn click_cycle(
        ctx: &egui::Context,
        plot: &mut Plot,
        screen: egui::Vec2,
        px: Pos2,
        button: egui::PointerButton,
    ) -> PlotResponse {
        let mut press = screen_input(screen);
        press.events.push(egui::Event::PointerMoved(px));
        press.events.push(egui::Event::PointerButton {
            pos: px,
            button,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = run_frame(ctx, plot, press);
        let mut release = screen_input(screen);
        release.events.push(egui::Event::PointerButton {
            pos: px,
            button,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        run_frame(ctx, plot, release).0
    }

    #[test]
    fn middle_click_emits_no_click_event() {
        let screen = egui::vec2(200.0, 200.0);
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let resp = click_cycle(
            &ctx,
            &mut plot,
            screen,
            area.center(),
            egui::PointerButton::Middle,
        );
        assert!(
            !matches!(
                resp.pointer_event,
                Some(interaction::PlotPointerEvent::Clicked { .. })
            ),
            "{:?}",
            resp.pointer_event
        );
    }

    #[test]
    fn right_click_emits_clicked_with_correct_button() {
        // silx's ClickOrDrag clickButtons are (LEFT, RIGHT).
        let screen = egui::vec2(200.0, 200.0);

        let (button, expected) = (
            egui::PointerButton::Secondary,
            interaction::MouseButton::Right,
        );
        // The Secondary click opens the right-click context menu (silx
        // `contextMenuEvent`) and still reports its `mouseClicked` event.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let px = area.center();

        let resp = click_cycle(&ctx, &mut plot, screen, px, button);
        match resp.pointer_event {
            Some(interaction::PlotPointerEvent::Clicked {
                button: got, data, ..
            }) => {
                assert_eq!(got, expected, "button for {button:?}");
                // Data coordinate is still the transform inverse of the pixel.
                let want = resp.transform.pixel_to_data(px);
                assert!((data.0 - want.0).abs() < 1e-6, "x {data:?} {want:?}");
                assert!((data.1 - want.1).abs() < 1e-6, "y {data:?} {want:?}");
            }
            other => panic!("expected Clicked({expected:?}), got {other:?}"),
        }
    }

    #[test]
    fn double_click_emits_double_clicked_event() {
        // silx emits mouseDoubleClicked only for the left button; detect_pointer_event
        // checks response.double_clicked() before the single-click loop. Two rapid
        // left press/release cycles at one pixel, with explicit close timestamps
        // inside egui's double-click delay, make the run deterministic.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let px = area.center();

        let button_frame = |pressed: bool, time: f64| {
            let mut raw = screen_input(screen);
            raw.time = Some(time);
            raw.events.push(egui::Event::PointerMoved(px));
            raw.events.push(egui::Event::PointerButton {
                pos: px,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            raw
        };

        // First click (press @0.10, release @0.12), then a second click within
        // egui's default 0.30s double-click delay (press @0.18, release @0.20).
        let _ = run_frame(&ctx, &mut plot, button_frame(true, 0.10));
        let _ = run_frame(&ctx, &mut plot, button_frame(false, 0.12));
        let _ = run_frame(&ctx, &mut plot, button_frame(true, 0.18));
        let (resp, _) = run_frame(&ctx, &mut plot, button_frame(false, 0.20));

        match resp.pointer_event {
            Some(interaction::PlotPointerEvent::DoubleClicked { button, .. }) => {
                assert_eq!(button, interaction::MouseButton::Left);
            }
            other => panic!("expected DoubleClicked, got {other:?}"),
        }
    }

    /// Two left clicks at `px`, `gap` seconds apart; returns the event of the
    /// second click's release frame and the data area.
    fn two_left_clicks(
        gap: f64,
        second_px: Pos2,
        item_hit: Option<&dyn Fn(Pos2) -> bool>,
    ) -> (Option<interaction::PlotPointerEvent>, Rect) {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (_r, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let first = area.center();
        let frame = |px: Pos2, pressed: bool, time: f64| {
            let mut raw = screen_input(screen);
            raw.time = Some(time);
            raw.events.push(egui::Event::PointerMoved(px));
            raw.events.push(egui::Event::PointerButton {
                pos: px,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            raw
        };
        let mut last = None;
        for (px, pressed, time) in [
            (first, true, 0.10),
            (first, false, 0.12),
            (second_px, true, 0.10 + gap),
            (second_px, false, 0.12 + gap),
        ] {
            let raw = frame(px, pressed, time);
            let _ = ctx.run_headless(raw, |ui| {
                let mut view = PlotView::new();
                if let Some(hit) = item_hit {
                    view = view.with_item_hit(hit);
                }
                last = Some(view.show(ui, &mut plot).pointer_event);
            });
        }
        (last.unwrap(), area)
    }

    #[test]
    fn double_click_uses_silx_window_and_first_click_position() {
        // 0.35 s is outside egui's own 0.3 s delay but inside silx's 0.4 s.
        let second = two_left_clicks(0.35, egui::pos2(0.0, 0.0), None);
        let area = second.1;
        let off = area.center() + egui::vec2(3.0, 2.0);
        let (event, _) = two_left_clicks(0.35, off, None);
        match event {
            Some(interaction::PlotPointerEvent::DoubleClicked { pixel, .. }) => {
                assert_eq!(pixel, (area.center().x, area.center().y));
            }
            other => panic!("expected DoubleClicked, got {other:?}"),
        }
        // Past 0.4 s it is a plain click again.
        let (event, _) = two_left_clicks(0.45, off, None);
        assert!(
            matches!(event, Some(interaction::PlotPointerEvent::Clicked { .. })),
            "{event:?}"
        );
    }

    #[test]
    fn double_click_is_not_emitted_over_an_item() {
        let off = egui::pos2(100.0, 100.0);
        let hit = |_: Pos2| true;
        let (event, _) = two_left_clicks(0.2, off, Some(&hit));
        assert!(
            matches!(event, Some(interaction::PlotPointerEvent::Clicked { .. })),
            "{event:?}"
        );
    }

    #[test]
    fn click_events_follow_the_interaction_mode() {
        // silx `DrawMode` (PlotInteraction.py:1707-1728) has no click handler;
        // `ItemsInteraction.click` (l.1186-1205) has no double click.
        use PlotInteractionMode as Mode;
        use interaction::PlotPointerEvent as Event;
        let kind = |e: Option<Event>| match e {
            Some(Event::Clicked { .. }) => "clicked",
            Some(Event::DoubleClicked { .. }) => "double",
            None => "none",
            Some(_) => "other",
        };
        for (mode, button, want) in [
            (
                Mode::Zoom,
                egui::PointerButton::Primary,
                ["clicked", "double"],
            ),
            (
                Mode::Pan,
                egui::PointerButton::Primary,
                ["clicked", "double"],
            ),
            (
                Mode::Select,
                egui::PointerButton::Primary,
                ["clicked", "clicked"],
            ),
            (
                Mode::Select,
                egui::PointerButton::Secondary,
                ["clicked", "clicked"],
            ),
            (Mode::Draw, egui::PointerButton::Primary, ["none", "none"]),
            (
                Mode::MaskDraw,
                egui::PointerButton::Primary,
                ["none", "none"],
            ),
            (
                Mode::RoiCreate(RoiDrawKind::Rect),
                egui::PointerButton::Secondary,
                // The second click closes the menu: the position is re-sent.
                ["none", "other"],
            ),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let screen = egui::vec2(200.0, 200.0);
            let mut frame = |events: Vec<egui::Event>, time: f64| {
                let mut raw = screen_input(screen);
                raw.time = Some(time);
                raw.events = events;
                let mut out = None;
                let _ = ctx.run_headless(raw, |ui| {
                    let r = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    out = Some(r.pointer_event);
                });
                out.unwrap()
            };
            let _ = frame(vec![], 0.0);
            let px = egui::pos2(100.0, 100.0);
            let press = |pressed| egui::Event::PointerButton {
                pos: px,
                button,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let _ = frame(vec![egui::Event::PointerMoved(px)], 0.05);
            let got = [0.10, 0.20].map(|time| {
                let _ = frame(vec![press(true)], time);
                kind(frame(vec![press(false)], time + 0.02))
            });
            assert_eq!(got, want, "{mode:?} {button:?}");
        }
    }

    #[test]
    fn double_click_no_longer_resets_view() {
        // silx binds the view reset to the right-click context menu (Zoom Back /
        // Reset Zoom), not to a double-click. A double-click must therefore leave
        // the limits untouched; the reset is reachable only through the menu.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        // Frame 1 discovers the data area.
        let (_r0, area) = run_frame(&ctx, &mut plot, screen_input(screen));
        let px = area.center();
        // Move the view away from home, as a pan/zoom would.
        plot.limits = (5.0, 15.0, 5.0, 15.0);

        let button_frame = |pressed: bool, time: f64| {
            let mut raw = screen_input(screen);
            raw.time = Some(time);
            raw.events.push(egui::Event::PointerMoved(px));
            raw.events.push(egui::Event::PointerButton {
                pos: px,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            raw
        };

        // Two rapid clicks within egui's default double-click delay.
        let _ = run_frame(&ctx, &mut plot, button_frame(true, 0.10));
        let _ = run_frame(&ctx, &mut plot, button_frame(false, 0.12));
        let _ = run_frame(&ctx, &mut plot, button_frame(true, 0.18));
        let (resp, _) = run_frame(&ctx, &mut plot, button_frame(false, 0.20));

        // The double-click still fires its event (silx mouseDoubleClicked)...
        assert!(matches!(
            resp.pointer_event,
            Some(interaction::PlotPointerEvent::DoubleClicked { .. })
        ));
        // ...but no longer reverts the view to the first-shown limits.
        assert_eq!(plot.limits, (5.0, 15.0, 5.0, 15.0));
    }

    #[test]
    fn arc_translation_mode_shows_a_grab_cursor_only_over_its_mid_handle() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut arc = ManagedRoi::new(crate::core::roi::Roi::Arc(ArcGeometry::Circle {
            center: (2.0, 2.0),
            radius: 5.0,
            weight: 1.0,
            start_angle: 0.0,
            end_angle: std::f64::consts::FRAC_PI_2,
        }));
        assert!(arc.set_interaction_mode(crate::core::roi::RoiInteractionMode::ArcTranslation));
        arc.editable = true;
        plot.add_roi(arc);
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);
        let (r0, _) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let t = r0.transform;
        let mut cursor = |data: (f64, f64)| {
            let p = t.data_to_pixel(data.0, data.1);
            ctx.run_headless(move_to(screen, p), |ui| {
                let _ = PlotView::new().show_with_interaction(ui, &mut plot, mode);
            })
            .platform_output
            .cursor_icon
        };
        // Start point (7, 2): hidden in translation mode, so not grabbable.
        assert_eq!(cursor((7.0, 2.0)), egui::CursorIcon::Default);
        // Mid handle at radius 5, mid angle 45 degrees.
        let m = 5.0 * std::f64::consts::FRAC_1_SQRT_2;
        assert_ne!(cursor((2.0 + m, 2.0 + m)), egui::CursorIcon::Default);
    }

    #[test]
    fn selectable_marker_that_cannot_be_dragged_shows_the_pointing_cursor() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (_r, area) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            screen_input(screen),
        );
        let c = area.center();
        let mut cursor = |selectable: bool| {
            let hit = move |_p: Pos2| selectable;
            let out = ctx.run_headless(move_to(screen, c), |ui| {
                let _ = PlotView::new()
                    .with_marker_selectable(&hit)
                    .show_with_interaction(ui, &mut plot, PlotInteractionMode::Select);
            });
            out.platform_output.cursor_icon
        };
        assert_eq!(cursor(true), egui::CursorIcon::PointingHand);
        assert_eq!(cursor(false), egui::CursorIcon::Default);
    }

    #[test]
    fn graph_cursor_shape_applies_over_the_plot() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        let screen = egui::vec2(200.0, 200.0);
        let (_r, area) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            screen_input(screen),
        );
        let mut cursor = |shape: Option<interaction::CursorShape>| {
            let out = ctx.run_headless(move_to(screen, area.center()), |ui| {
                let _ = PlotView::new()
                    .with_graph_cursor(shape)
                    .show_with_interaction(ui, &mut plot, PlotInteractionMode::Select);
            });
            out.platform_output.cursor_icon
        };
        assert_eq!(
            cursor(Some(interaction::CursorShape::SizeAll)),
            egui::CursorIcon::Move
        );
        assert_eq!(cursor(None), egui::CursorIcon::Default);
    }

    /// Drag over a draggable item with `rois` on a (0, 10) plot in `mode`,
    /// release, and return each frame's response.
    fn drag_over_item(
        plot: &mut Plot,
        mode: PlotInteractionMode,
        from: (f64, f64),
        by: egui::Vec2,
    ) -> [PlotResponse; 2] {
        let ctx = egui::Context::default();
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (r0, _) = run_mode_frame(&ctx, plot, mode, screen_input(screen));
        let a = r0.transform.data_to_pixel(from.0, from.1);
        let pick = |_p: Pos2| Some(9u64);
        let mut frame = |raw| {
            let mut out = None;
            let _ = ctx.run_headless(raw, |ui| {
                out = Some(
                    PlotView::new()
                        .with_draggable_item(&pick)
                        .show_with_interaction(ui, plot, mode),
                );
            });
            out.unwrap()
        };
        let _ = frame(press_at(screen, a));
        let moved = frame(move_to(screen, a + by));
        let released = frame(release_at(screen, a + by));
        [moved, released]
    }

    #[test]
    fn draggable_item_drag_runs_no_box_zoom() {
        // silx ZoomAndSelect.beginDrag: zoom only when no item takes the drag.
        let mut plot = Plot::new(0);
        let [moved, _] = drag_over_item(
            &mut plot,
            PlotInteractionMode::Zoom,
            (5.0, 5.0),
            egui::vec2(30.0, 20.0),
        );
        assert!(moved.item_drag.is_some());
        assert_eq!(plot.limits, (0.0, 10.0, 0.0, 10.0), "no box zoom");
    }

    #[test]
    fn roi_over_a_draggable_item_takes_the_drag_alone() {
        // silx picks the topmost draggable: ROI handles are markers, above images.
        let mut plot = Plot::new(0);
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (1.0, 9.0),
            y: (1.0, 9.0),
        }));
        plot.rois[0].editable = true;
        let [moved, released] = drag_over_item(
            &mut plot,
            PlotInteractionMode::Select,
            (5.0, 5.0),
            egui::vec2(30.0, 20.0),
        );
        assert_eq!(moved.roi_changed, Some(0));
        assert_eq!(moved.item_drag, None);
        assert_eq!(released.roi_editing_finished, Some(0));
    }

    #[test]
    fn draggable_item_drag_reports_steps_and_blocks_pan() {
        // silx ItemsInteraction + DraggableMixIn: the drag grabs the picked item,
        // each step is (previous, current) in data coordinates, and it wins over
        // the primary-drag pan.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::Pan;
        let screen = egui::vec2(200.0, 200.0);
        let (_r, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let c = area.center();
        let pick = |_p: Pos2| Some(9u64);
        let mut frame = |raw| {
            let mut out = None;
            let _ = ctx.run_headless(raw, |ui| {
                out = Some(
                    PlotView::new()
                        .with_draggable_item(&pick)
                        .show_with_interaction(ui, &mut plot, mode),
                );
            });
            out.unwrap()
        };
        let _ = frame(press_at(screen, c));
        let r1 = frame(move_to(screen, c + egui::vec2(10.0, 0.0)));
        let s1 = r1.item_drag.expect("first step on the grab frame");
        assert_eq!(s1.handle, 9u64);
        let r2 = frame(move_to(screen, c + egui::vec2(20.0, 0.0)));
        let s2 = r2.item_drag.expect("second step");
        assert_eq!(s2.from, s1.to, "each step starts where the last ended");
        assert!(s2.to.0 > s2.from.0);
        assert_eq!(
            plot.limits,
            (0.0, 10.0, 0.0, 10.0),
            "the item drag beat the pan"
        );
    }

    #[test]
    fn mode_change_cancels_the_drag_in_progress() {
        // silx setInteractiveMode -> eventHandler.cancel(): the old mode's drag
        // ends silently, and the held button does not start another in the new.
        use crate::core::marker::Marker;
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let (r0, area) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            screen_input(screen),
        );
        let c = area.center();
        let (mx, my) = r0.transform.pixel_to_data(c);
        let mut marker = Marker::point(mx, my);
        marker.is_draggable = true;
        plot.add_marker(marker);
        plot.marker_handles.push(42);
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            press_at(screen, c),
        );
        let (r1, _) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            move_to(screen, c + egui::vec2(12.0, 0.0)),
        );
        assert_eq!(r1.marker_drag_started, Some(42));
        let limits = plot.limits;
        let (r2, _) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Pan,
            move_to(screen, c + egui::vec2(30.0, 0.0)),
        );
        assert_eq!(r2.marker_moved, None, "the marker drag was cancelled");
        assert_eq!(plot.limits, limits, "the held button does not pan");
    }

    #[test]
    fn select_draw_gives_a_press_on_an_item_to_the_item() {
        // silx DrawSelectMode: a press on a draggable marker is the marker's; a
        // press elsewhere still draws.
        use crate::core::marker::Marker;
        let screen = egui::vec2(200.0, 200.0);
        let run = |on_marker: bool| {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(interaction::DrawMode::Line);
            let frame =
                |ctx: &egui::Context, plot: &mut Plot, draw: &mut interaction::DrawState, raw| {
                    let mut out = None;
                    let _ = ctx.run_headless(raw, |ui| {
                        out = Some(PlotView::new().with_select_draw().show_with_draw(
                            ui,
                            plot,
                            draw,
                            interaction::SelectionStyle::default(),
                        ));
                    });
                    out.unwrap()
                };
            let d0 = frame(&ctx, &mut plot, &mut draw, screen_input(screen));
            let c = d0.plot.transform.area.center();
            let (mx, my) = d0.plot.transform.pixel_to_data(c);
            let mut marker = Marker::point(mx, my);
            marker.is_draggable = true;
            plot.add_marker(marker);
            plot.marker_handles.push(7);
            let start = if on_marker {
                c
            } else {
                c + egui::vec2(50.0, 50.0)
            };
            let _ = frame(&ctx, &mut plot, &mut draw, press_at(screen, start));
            let d = frame(
                &ctx,
                &mut plot,
                &mut draw,
                move_to(screen, start + egui::vec2(12.0, 9.0)),
            );
            (d.plot.marker_drag_started, draw.is_active())
        };
        assert_eq!(run(true), (Some(7), false));
        assert_eq!(run(false), (None, true));
    }

    #[test]
    fn a_select_draw_in_progress_keeps_the_pointer_from_items() {
        // silx `FocusManager.Focus` forwards every event to the draw handler.
        use crate::core::marker::Marker;
        let screen = egui::vec2(200.0, 200.0);
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut draw = interaction::DrawState::new(interaction::DrawMode::Polygon);
        let mut frame = |plot: &mut Plot, raw| {
            let mut out = None;
            let output = ctx.run_headless(raw, |ui| {
                out = Some(PlotView::new().with_select_draw().show_with_draw(
                    ui,
                    plot,
                    &mut draw,
                    interaction::SelectionStyle::default(),
                ));
            });
            (out.unwrap().plot, output.platform_output.cursor_icon)
        };
        let (r, _) = frame(&mut plot, screen_input(screen));
        let start = r.transform.area.center();
        let at = start + egui::vec2(30.0, 20.0);
        let (x, y) = r.transform.pixel_to_data(at);
        plot.add_marker(Marker::point(x, y).with_draggable(true));
        plot.marker_handles.push(7);
        let _ = frame(&mut plot, press_at(screen, start));
        let _ = frame(&mut plot, release_at(screen, start));
        let (_, cursor) = frame(&mut plot, move_to(screen, at));
        assert_eq!(cursor, egui::CursorIcon::Default);
        let _ = frame(&mut plot, press_at(screen, at));
        let (r, _) = frame(&mut plot, release_at(screen, at));
        assert_eq!(r.pointer_event, None, "the click is a vertex");
        let _ = frame(&mut plot, press_at(screen, at));
        let (r, _) = frame(&mut plot, move_to(screen, at + egui::vec2(12.0, 9.0)));
        assert_eq!(r.marker_drag_started, None);
    }

    #[test]
    fn two_and_one_point_draws_act_on_the_press_and_polylines_after_5px() {
        // silx Select2Points / Select1Point start on the press and follow every
        // move; SelectFreeLine is a ClickOrDrag.
        use interaction::{DrawEvent, DrawMode};
        let screen = egui::vec2(200.0, 200.0);
        for (mode, on_press, on_nudge) in [
            (DrawMode::Line, 0, 1),
            (DrawMode::Rectangle, 0, 1),
            (DrawMode::HLine, 1, 1),
            (DrawMode::FreeHand, 0, 0),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(mode);
            let (_, area) = run_draw_frame(&ctx, &mut plot, &mut draw, screen_input(screen));
            let c = area.center();
            let nudged = c + egui::vec2(2.0, 1.0);
            let (d, _) = run_draw_frame(&ctx, &mut plot, &mut draw, press_at(screen, c));
            assert_eq!(d.plot.draw_events.len(), on_press, "{mode:?} press");
            assert_eq!(draw.is_active(), mode != DrawMode::FreeHand, "{mode:?}");
            let (d, _) = run_draw_frame(&ctx, &mut plot, &mut draw, move_to(screen, nudged));
            assert_eq!(d.plot.draw_events.len(), on_nudge, "{mode:?} move");
            let (d, _) = run_draw_frame(&ctx, &mut plot, &mut draw, release_at(screen, nudged));
            let finished = d
                .plot
                .draw_events
                .iter()
                .any(|e| matches!(e, DrawEvent::Finished { .. }));
            assert!(finished, "{mode:?} release");
        }
    }

    #[test]
    fn a_point_draw_creates_only_on_a_click() {
        // silx `RegionOfInterestManager._handleInteraction` creates a point on
        // `mouseClicked` alone (tools/roi.py:481-485).
        let screen = egui::vec2(200.0, 200.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Point);
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let (_, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center();
        let b = a + egui::vec2(25.0, 15.0);
        for raw in [
            press_at(screen, a),
            move_to(screen, b),
            release_at(screen, b),
        ] {
            let _ = run_mode_frame(&ctx, &mut plot, mode, raw);
        }
        assert!(plot.rois.is_empty(), "a drag creates nothing");
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        assert!(plot.rois.is_empty(), "a press creates nothing");
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, a));
        assert_eq!(plot.rois.len(), 1, "the release of a click does");
    }

    #[test]
    fn point_creation_keeps_the_item_interaction() {
        // silx `_restart` runs point and cross creation in "select" mode: the
        // ROIs already there are dragged and selected as in any other.
        let screen = egui::vec2(200.0, 200.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Point);
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut roi = ManagedRoi::new(Roi::Point { x: 5.0, y: 5.0 });
        roi.selectable = true;
        roi.editable = true;
        plot.add_roi(roi);
        let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let (resp, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let at = resp.transform.data_to_pixel(5.0, 5.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, at));
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, at));
        assert_eq!(
            resp.roi_make_current,
            Some(0),
            "the ROI clicked, not the new one"
        );
        assert_eq!(plot.rois.len(), 2);
        plot.remove_roi(1);

        let to = at + egui::vec2(25.0, 15.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, at));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, to));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, to));
        assert_eq!(plot.rois.len(), 1, "a drag creates nothing");
        let (x, y) = resp.transform.pixel_to_data(to);
        let Roi::Point { x: px, y: py } = plot.rois[0].roi else {
            panic!("a point");
        };
        assert!(
            (px - x).abs() < 1e-9 && (py - y).abs() < 1e-9,
            "and moves the ROI"
        );

        // The middle button pans past silx's drag threshold, not from its press.
        let before = plot.limits;
        let a = area.center() - egui::vec2(40.0, 40.0);
        let middle = egui::PointerButton::Middle;
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_button_at(screen, a, middle));
        let nudged = a + egui::vec2(2.0, 1.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, nudged));
        assert_eq!(plot.limits, before, "under the threshold");
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, a + egui::vec2(20.0, 0.0)),
        );
        assert_ne!(plot.limits, before);
        let raw = release_button_at(screen, a + egui::vec2(20.0, 0.0), middle);
        let _ = run_mode_frame(&ctx, &mut plot, mode, raw);

        // silx select mode has no double click.
        let c = area.center() + egui::vec2(40.0, 40.0);
        for _ in 0..2 {
            let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
            let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, c));
            assert!(
                matches!(
                    resp.pointer_event,
                    Some(interaction::PlotPointerEvent::Clicked { .. })
                ),
                "{:?}",
                resp.pointer_event
            );
        }
    }

    #[test]
    fn a_roi_being_drawn_follows_the_pointer_through_a_pan() {
        // silx `_FocusManagerWithMiddlePan` hands a move to the pan first, so
        // the draw reads the pointer in the panned view.
        let screen = egui::vec2(200.0, 200.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let (_, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let c = area.center();
        let far = c + egui::vec2(20.0, 10.0);
        let moved = far + egui::vec2(15.0, 5.0);
        let middle = egui::PointerButton::Middle;
        for raw in [
            press_at(screen, c),
            release_at(screen, c),
            move_to(screen, far),
            press_button_at(screen, far, middle),
        ] {
            let _ = run_mode_frame(&ctx, &mut plot, mode, raw);
        }
        let before = plot.limits;
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, moved));
        assert_ne!(plot.limits, before, "panned");
        let Roi::Line { end, .. } = plot.rois[0].roi else {
            panic!("a line");
        };
        let under = resp.transform.pixel_to_data(moved);
        assert!(
            (end.0 - under.0).abs() < 1e-9 && (end.1 - under.1).abs() < 1e-9,
            "{end:?} is not {under:?}"
        );
    }

    #[test]
    fn back_and_forward_buttons_do_nothing_on_the_plot() {
        // silx `_MOUSE_BTNS` holds left, right and middle only.
        for button in [egui::PointerButton::Extra1, egui::PointerButton::Extra2] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let before = plot.limits;
            let mode = PlotInteractionMode::Pan;
            let screen = egui::vec2(200.0, 200.0);
            let (_, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let a = area.center();
            let b = a + egui::vec2(25.0, 15.0);
            let _ = run_mode_frame(&ctx, &mut plot, mode, press_button_at(screen, a, button));
            let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
            let raw = release_button_at(screen, b, button);
            let _ = run_mode_frame(&ctx, &mut plot, mode, raw);
            assert_eq!(plot.limits, before, "{button:?} drag");
            let _ = run_mode_frame(&ctx, &mut plot, mode, press_button_at(screen, a, button));
            let raw = release_button_at(screen, a, button);
            let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, raw);
            assert_eq!(resp.pointer_event, None, "{button:?} click");
        }
    }

    #[test]
    fn draw_modes_pan_with_the_middle_button_from_its_press() {
        // silx `_FocusManagerWithMiddlePan`: the middle button pans without a
        // drag threshold, whether or not the left button is drawing.
        use interaction::DrawMode;
        let screen = egui::vec2(200.0, 200.0);
        let middle = egui::PointerButton::Middle;
        for (select_draw, mode, left_first) in [
            (false, DrawMode::Line, false),
            (false, DrawMode::Line, true),
            (false, DrawMode::FreeHand, true),
            (true, DrawMode::Line, true),
        ] {
            let case = (select_draw, mode, left_first);
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(mode);
            let frame = |plot: &mut Plot, draw: &mut interaction::DrawState, raw| {
                let mut out = None;
                let _ = ctx.run_headless(raw, |ui| {
                    let view = if select_draw {
                        PlotView::new().with_select_draw()
                    } else {
                        PlotView::new()
                    };
                    let style = interaction::SelectionStyle::default();
                    out = Some(view.show_with_draw(ui, plot, draw, style));
                });
                out.unwrap().plot
            };
            let area = frame(&mut plot, &mut draw, screen_input(screen))
                .transform
                .area;
            let c = area.center();
            let far = c + egui::vec2(20.0, 10.0);
            if left_first {
                let _ = frame(&mut plot, &mut draw, press_at(screen, c));
                let _ = frame(&mut plot, &mut draw, move_to(screen, far));
            }
            let before = plot.limits;
            let _ = frame(&mut plot, &mut draw, press_button_at(screen, far, middle));
            let moved = far + egui::vec2(2.0, 0.0);
            let d = frame(&mut plot, &mut draw, move_to(screen, moved));
            assert!(plot.limits.0 < before.0, "{case:?}: {:?}", plot.limits);
            assert_eq!(draw.is_active(), left_first, "{case:?}");
            assert_eq!(!d.draw_events.is_empty(), left_first, "{case:?}");
            let raw = release_button_at(screen, moved, middle);
            let _ = frame(&mut plot, &mut draw, raw);
            let panned = plot.limits;
            if !left_first {
                let _ = frame(&mut plot, &mut draw, press_at(screen, c));
            }
            let _ = frame(&mut plot, &mut draw, move_to(screen, c));
            assert_eq!(plot.limits, panned, "{case:?}: the pan ended");
            let d = frame(&mut plot, &mut draw, release_at(screen, c));
            assert!(
                d.draw_events
                    .iter()
                    .any(|e| matches!(e, interaction::DrawEvent::Finished { .. })),
                "{case:?}: {:?}",
                d.draw_events
            );
        }
    }

    #[test]
    fn polygon_vertex_spacing_scales_with_the_pixel_ratio() {
        // silx `getDragThreshold`: 4 * devicePixelRatio.
        let screen = egui::vec2(200.0, 200.0);
        for (ratio, vertices) in [(1.0, 3), (2.0, 2)] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(interaction::DrawMode::Polygon);
            let mut frame = |mut raw: egui::RawInput| {
                raw.viewports
                    .entry(raw.viewport_id)
                    .or_default()
                    .native_pixels_per_point = Some(ratio);
                run_draw_frame(&ctx, &mut plot, &mut draw, raw).1
            };
            frame(screen_input(screen));
            let c = frame(screen_input(screen)).center();
            for p in [c, c + egui::vec2(6.0, 0.0)] {
                frame(press_at(screen, p));
                frame(release_at(screen, p));
            }
            assert_eq!(ctx.pixels_per_point(), ratio);
            assert_eq!(draw.preview().unwrap().len(), vertices, "ratio {ratio}");
        }
    }

    #[test]
    fn draw_mode_does_not_drag_markers() {
        // silx DrawMode holds only the draw handler (no ItemsInteraction), so a
        // draggable marker under the press is not grabbed.
        use crate::core::marker::Marker;
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut draw = interaction::DrawState::new(interaction::DrawMode::Line);
        let screen = egui::vec2(200.0, 200.0);
        let (d0, area) = run_draw_frame(&ctx, &mut plot, &mut draw, screen_input(screen));
        let c = area.center();
        let (mx, my) = d0.plot.transform.pixel_to_data(c);
        let mut marker = Marker::point(mx, my);
        marker.is_draggable = true;
        plot.add_marker(marker);
        plot.marker_handles.push(7);
        let _ = run_draw_frame(&ctx, &mut plot, &mut draw, press_at(screen, c));
        let (d, _) = run_draw_frame(
            &ctx,
            &mut plot,
            &mut draw,
            move_to(screen, c + egui::vec2(12.0, 9.0)),
        );
        assert_eq!(d.plot.marker_drag_started, None);
        assert_eq!(d.plot.marker_moved, None);
        assert!(draw.is_active(), "the draw took the drag");
    }

    #[test]
    fn freehand_first_drag_frame_surfaces_two_draw_events() {
        // silx notifies beginDrag then drag when a freehand drag starts; the
        // frame carries both, oldest first.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut draw = interaction::DrawState::new(interaction::DrawMode::FreeHand);
        let screen = egui::vec2(200.0, 200.0);
        let (_d0, area) = run_draw_frame(&ctx, &mut plot, &mut draw, screen_input(screen));
        let p0 = area.center();
        let p1 = p0 + egui::vec2(30.0, 10.0);
        let btn = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let mut f1 = screen_input(screen);
        f1.events.push(egui::Event::PointerMoved(p0));
        f1.events.push(btn(p0, true));
        let _ = run_draw_frame(&ctx, &mut plot, &mut draw, f1);
        let mut f2 = screen_input(screen);
        f2.events.push(egui::Event::PointerMoved(p1));
        let (resp, _) = run_draw_frame(&ctx, &mut plot, &mut draw, f2);
        let lens: Vec<usize> = resp
            .plot
            .draw_events
            .iter()
            .map(|e| match e {
                interaction::DrawEvent::InProgress { points, .. } => points.len(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(lens, vec![1, 2]);
    }

    #[test]
    fn show_with_draw_surfaces_finished_draw_event_through_plot_response() {
        // A Line draw: press at one point, release at another -> Finished event,
        // surfaced through PlotResponse.draw_events.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut draw = interaction::DrawState::new(interaction::DrawMode::Line);
        let screen = egui::vec2(200.0, 200.0);

        // Frame 1: discover the data area.
        let (_d0, area) = run_draw_frame(&ctx, &mut plot, &mut draw, screen_input(screen));
        let p0 = area.center() - egui::vec2(20.0, 20.0);
        let p1 = area.center() + egui::vec2(20.0, 20.0);

        // Frame 2: press at p0 (drag start).
        let mut f2 = screen_input(screen);
        f2.events.push(egui::Event::PointerMoved(p0));
        f2.events.push(egui::Event::PointerButton {
            pos: p0,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = run_draw_frame(&ctx, &mut plot, &mut draw, f2);

        // Frame 3: drag to p1.
        let mut f3 = screen_input(screen);
        f3.events.push(egui::Event::PointerMoved(p1));
        let _ = run_draw_frame(&ctx, &mut plot, &mut draw, f3);

        // Frame 4: release at p1 -> Finished.
        let mut f4 = screen_input(screen);
        f4.events.push(egui::Event::PointerButton {
            pos: p1,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let (resp, _a) = run_draw_frame(&ctx, &mut plot, &mut draw, f4);

        match resp.plot.draw_events.as_slice() {
            [
                interaction::DrawEvent::Finished {
                    mode: interaction::DrawMode::Line,
                    ..
                },
            ] => {}
            other => panic!("expected one Finished Line draw event, got {other:?}"),
        }
    }

    #[test]
    fn plain_show_leaves_draw_event_none_and_surfaces_mode() {
        // The plain show path runs no draw state machine -> draw_events is empty,
        // and the interaction mode is surfaced read-only.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        let (resp, _area) = run_frame(&ctx, &mut plot, screen_input(egui::vec2(200.0, 200.0)));
        assert!(resp.draw_events.is_empty());
        assert_eq!(resp.interaction_mode, PlotInteractionMode::Zoom);
    }

    #[test]
    fn mask_draw_reserves_primary_drag_for_painting() {
        // MaskDraw is its own pencil-draw mode, distinct from Pan and Zoom, and
        // it reserves the primary drag entirely: apply_interaction must run no
        // primary-drag pan, no box zoom, and no ROI-edge grab in MaskDraw (silx
        // pencil draw interaction owns the drag). Assert the exact gating
        // booleans apply_interaction computes for each mode at the boundary.
        assert_ne!(PlotInteractionMode::MaskDraw, PlotInteractionMode::Pan);
        assert_ne!(PlotInteractionMode::MaskDraw, PlotInteractionMode::Zoom);
        assert_ne!(PlotInteractionMode::MaskDraw, PlotInteractionMode::Select);

        // (pans, box_zooms, grabs_roi_edge) per mode.
        assert_eq!(
            primary_drag_gestures(PlotInteractionMode::MaskDraw),
            (false, false, false),
            "MaskDraw must fire no primary-drag plot gesture",
        );
        assert_eq!(
            primary_drag_gestures(PlotInteractionMode::Pan),
            (true, false, true),
        );
        assert_eq!(
            primary_drag_gestures(PlotInteractionMode::Zoom),
            (false, true, true),
        );
        assert_eq!(
            primary_drag_gestures(PlotInteractionMode::Select),
            (false, false, true),
        );

        // The ROI-edge-grab gate (also used for the hover resize cursor) skips
        // the modes that reserve the primary drag: those that draw.
        assert!(!mode_hovers_items(PlotInteractionMode::MaskDraw));
        assert!(mode_hovers_items(PlotInteractionMode::Pan));
        assert!(mode_hovers_items(PlotInteractionMode::Zoom));
        assert!(mode_hovers_items(PlotInteractionMode::Select));
    }

    /// Run a headless frame with an explicit interaction mode.
    fn run_mode_frame(
        ctx: &egui::Context,
        plot: &mut Plot,
        mode: PlotInteractionMode,
        raw: egui::RawInput,
    ) -> (PlotResponse, Rect) {
        let mut captured: Option<(PlotResponse, Rect)> = None;
        let _ = ctx.run_headless(raw, |ui| {
            let resp = PlotView::new().show_with_interaction(ui, plot, mode);
            let area = resp.transform.area;
            captured = Some((resp, area));
        });
        captured.expect("ui ran")
    }

    /// Every stroke colour in `shape` (recursing through `Shape::Vec`).
    fn stroke_colors(shape: &egui::Shape, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Vec(v) => v.iter().for_each(|s| stroke_colors(s, out)),
            egui::Shape::LineSegment { stroke, .. } => out.push(stroke.color),
            egui::Shape::Path(p) => {
                if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                    out.push(c);
                }
            }
            _ => {}
        }
    }

    /// Stroke colours painted in one frame of `mode`.
    fn frame_stroke_colors(
        ctx: &egui::Context,
        plot: &mut Plot,
        mode: PlotInteractionMode,
        raw: egui::RawInput,
    ) -> Vec<egui::Color32> {
        let out = ctx.run_headless(raw, |ui| {
            PlotView::new().show_with_interaction(ui, plot, mode);
        });
        let mut colors = Vec::new();
        for clipped in &out.shapes {
            stroke_colors(&clipped.shape, &mut colors);
        }
        colors
    }

    fn press_at(screen: egui::Vec2, p: Pos2) -> egui::RawInput {
        press_button_at(screen, p, egui::PointerButton::Primary)
    }

    fn press_button_at(screen: egui::Vec2, p: Pos2, button: egui::PointerButton) -> egui::RawInput {
        let mut raw = screen_input(screen);
        raw.events.push(egui::Event::PointerMoved(p));
        raw.events.push(egui::Event::PointerButton {
            pos: p,
            button,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        raw
    }

    fn move_to(screen: egui::Vec2, p: Pos2) -> egui::RawInput {
        let mut raw = screen_input(screen);
        raw.events.push(egui::Event::PointerMoved(p));
        raw
    }

    fn release_at(screen: egui::Vec2, p: Pos2) -> egui::RawInput {
        release_button_at(screen, p, egui::PointerButton::Primary)
    }

    fn release_button_at(
        screen: egui::Vec2,
        p: Pos2,
        button: egui::PointerButton,
    ) -> egui::RawInput {
        let mut raw = screen_input(screen);
        raw.events.push(egui::Event::PointerButton {
            pos: p,
            button,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        raw
    }

    fn click_frames(
        ctx: &egui::Context,
        plot: &mut Plot,
        mode: PlotInteractionMode,
        p: Pos2,
    ) -> PlotResponse {
        let screen = egui::vec2(200.0, 200.0);
        let _ = run_mode_frame(ctx, plot, mode, press_at(screen, p));
        run_mode_frame(ctx, plot, mode, release_at(screen, p)).0
    }

    fn band_plot() -> (egui::Context, Plot, Pos2) {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (-1.0, 5.0, -2.0, 2.0);
        let mut band = ManagedRoi::new(crate::core::roi::Roi::Band {
            begin: (0.0, 0.0),
            end: (4.0, 0.0),
            width: 1.0,
        });
        band.selectable = true;
        plot.add_roi(band);
        let screen = egui::vec2(200.0, 200.0);
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Zoom,
            screen_input(screen),
        );
        let (resp, _) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Zoom,
            screen_input(screen),
        );
        let corner = resp.transform.data_to_pixel(2.0, 0.2);
        (ctx, plot, corner)
    }

    /// A settled 200x200 plot over `(0, 10)` and its data area.
    fn settled_plot(mode: PlotInteractionMode) -> (egui::Context, Plot, Transform) {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        (ctx, plot, resp.transform)
    }

    /// Press at `from`, move to `to` and release there.
    fn drag_frames(
        ctx: &egui::Context,
        plot: &mut Plot,
        mode: PlotInteractionMode,
        from: Pos2,
        to: Pos2,
    ) {
        let screen = egui::vec2(200.0, 200.0);
        let _ = run_mode_frame(ctx, plot, mode, press_at(screen, from));
        let _ = run_mode_frame(ctx, plot, mode, move_to(screen, to));
        let _ = run_mode_frame(ctx, plot, mode, release_at(screen, to));
    }

    /// An editable triangle over [`settled_plot`] and the pixel of its second
    /// vertex.
    fn triangle_plot() -> (egui::Context, Plot, Transform, Pos2) {
        let (ctx, mut plot, t) = settled_plot(PlotInteractionMode::Zoom);
        let mut roi = ManagedRoi::new(crate::core::roi::Roi::Polygon {
            vertices: vec![(1.0, 1.0), (5.0, 1.0), (3.0, 5.0)],
        });
        roi.editable = true;
        plot.add_roi(roi);
        let vertex = t.data_to_pixel(5.0, 1.0);
        (ctx, plot, t, vertex)
    }

    /// Whether the polygon's centre handle sits on its shape.
    fn centre_released(managed: &ManagedRoi) -> bool {
        let fresh = ManagedRoi::new(managed.roi.clone());
        managed.handles().last().map(|h| h.pos) == fresh.handles().last().map(|h| h.pos)
    }

    #[test]
    fn a_mode_change_mid_drag_releases_the_polygon_centre() {
        let (ctx, mut plot, t, vertex) = triangle_plot();
        let screen = egui::vec2(200.0, 200.0);
        let zoom = PlotInteractionMode::Zoom;
        let _ = run_mode_frame(&ctx, &mut plot, zoom, press_at(screen, vertex));
        let to = t.data_to_pixel(9.0, 1.0);
        let _ = run_mode_frame(&ctx, &mut plot, zoom, move_to(screen, to));
        assert!(!centre_released(&plot.rois[0]), "held while dragged");
        let pan = PlotInteractionMode::Pan;
        let _ = run_mode_frame(&ctx, &mut plot, pan, screen_input(screen));
        assert!(centre_released(&plot.rois[0]));
    }

    #[test]
    fn a_drag_replaced_in_one_frame_releases_the_polygon_centre() {
        let (ctx, mut plot, t, vertex) = triangle_plot();
        let screen = egui::vec2(200.0, 200.0);
        let zoom = PlotInteractionMode::Zoom;
        let _ = run_mode_frame(&ctx, &mut plot, zoom, press_at(screen, vertex));
        let to = t.data_to_pixel(9.0, 1.0);
        let _ = run_mode_frame(&ctx, &mut plot, zoom, move_to(screen, to));
        // Release, press on empty plot and drag again before the next frame.
        let empty = t.data_to_pixel(8.0, 8.0);
        let mut raw = release_at(screen, to);
        raw.events.extend(press_at(screen, empty).events);
        let far = t.data_to_pixel(6.0, 6.0);
        raw.events.extend(move_to(screen, far).events);
        let _ = run_mode_frame(&ctx, &mut plot, zoom, raw);
        assert!(centre_released(&plot.rois[0]));
    }

    /// A ROI removed mid-drag takes its drag with it: the ROI that moves into
    /// its index stays put, and the removed one comes back released.
    #[test]
    fn removing_the_dragged_roi_ends_its_drag() {
        let (ctx, mut plot, t, vertex) = triangle_plot();
        let mut other = plot.rois[0].clone();
        other.roi = crate::core::roi::Roi::Polygon {
            vertices: vec![(6.0, 6.0), (8.0, 6.0), (7.0, 8.0)],
        };
        let kept = other.roi.clone();
        plot.add_roi(other);
        // The first ROI is on top of the pick order only if alone at the press.
        let screen = egui::vec2(200.0, 200.0);
        let zoom = PlotInteractionMode::Zoom;
        let _ = run_mode_frame(&ctx, &mut plot, zoom, press_at(screen, vertex));
        let to = t.data_to_pixel(9.0, 1.0);
        let _ = run_mode_frame(&ctx, &mut plot, zoom, move_to(screen, to));
        let removed = plot.rois[0].clone();
        assert!(!centre_released(&removed), "held while dragged");
        plot.remove_roi(0);
        let to = t.data_to_pixel(9.0, 3.0);
        let (resp, _) = run_mode_frame(&ctx, &mut plot, zoom, move_to(screen, to));
        assert_eq!(resp.roi_changed, None);
        assert_eq!(plot.rois[0].roi, kept);
        let (resp, _) = run_mode_frame(&ctx, &mut plot, zoom, release_at(screen, to));
        assert_eq!(resp.roi_editing_finished, None);
        plot.add_roi(removed);
        assert!(centre_released(&plot.rois[1]));
    }

    #[test]
    fn a_box_zoom_released_outside_the_data_area_stops_at_its_edge() {
        // silx `onMouseMove` / `onMouseRelease` project the pointer onto the
        // plot area (PlotWidget.py:3689-3699, :3714-3757).
        let mode = PlotInteractionMode::Zoom;
        let (ctx, mut plot, t) = settled_plot(mode);
        let from = t.area.center();
        drag_frames(&ctx, &mut plot, mode, from, Pos2::new(199.0, 199.0));
        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            (x0 - 5.0).abs() < 1e-4 && (y1 - 5.0).abs() < 1e-4,
            "{:?}",
            plot.limits
        );
        assert!(
            (x1 - 10.0).abs() < 1e-4 && y0.abs() < 1e-4,
            "{:?}",
            plot.limits
        );
    }

    #[test]
    fn a_pan_stops_when_the_pointer_leaves_the_data_area() {
        let mode = PlotInteractionMode::Pan;
        let (ctx, mut plot, t) = settled_plot(mode);
        let from = t.area.center();
        drag_frames(&ctx, &mut plot, mode, from, Pos2::new(199.0, from.y));
        let half = f64::from(t.area.width()) / 2.0;
        let moved = half * 10.0 / f64::from(t.area.width());
        assert!((plot.limits.0 + moved).abs() < 1e-4, "{:?}", plot.limits);
    }

    #[test]
    fn a_drag_pressed_beside_the_data_area_does_nothing() {
        // silx `onMousePress` takes a press in the plot area only
        // (PlotWidget.py:3710-3712).
        for mode in [PlotInteractionMode::Zoom, PlotInteractionMode::Pan] {
            let (ctx, mut plot, t) = settled_plot(mode);
            let margin = Pos2::new(t.area.left() - 5.0, t.area.center().y);
            drag_frames(&ctx, &mut plot, mode, margin, t.area.center());
            assert_eq!(plot.limits, (0.0, 10.0, 0.0, 10.0), "{mode:?}");
        }
    }

    #[test]
    fn clicking_the_current_roi_cycles_its_interaction_mode() {
        // silx `_plotSignals` / `__updateMode`: a click on the already-current
        // ROI advances to the next available interaction mode, wrapping.
        let (ctx, mut plot, p) = band_plot();
        let modes = plot.rois[0].roi.available_interaction_modes();
        let first = plot.rois[0].interaction_mode().expect("band has modes");

        let resp = click_frames(&ctx, &mut plot, PlotInteractionMode::Zoom, p);
        assert_eq!(resp.roi_make_current, Some(0), "first click selects");
        assert_eq!(resp.roi_set_interaction_mode, None, "and does not cycle");

        plot.set_current_roi(Some(0));
        let resp = click_frames(&ctx, &mut plot, PlotInteractionMode::Zoom, p);
        let next = modes[(modes.iter().position(|m| *m == first).unwrap() + 1) % modes.len()];
        assert_eq!(resp.roi_set_interaction_mode, Some((0, next)));
    }

    #[test]
    fn a_click_selects_a_roi_in_every_mode_that_has_items_interaction() {
        // silx Zoom/Pan/Select all run `ItemsInteraction`; the draw modes do not.
        for (mode, selects) in [
            (PlotInteractionMode::Zoom, true),
            (PlotInteractionMode::Pan, true),
            (PlotInteractionMode::Select, true),
            (PlotInteractionMode::MaskDraw, false),
            (PlotInteractionMode::Draw, false),
        ] {
            let (ctx, mut plot, p) = band_plot();
            let resp = click_frames(&ctx, &mut plot, mode, p);
            assert_eq!(resp.roi_make_current, selects.then_some(0), "{mode:?}");
        }
    }

    #[test]
    fn roi_create_mode_reserves_primary_drag_like_mask_draw() {
        // RoiCreate, like MaskDraw, must fire no primary-drag pan, box zoom, or
        // ROI-edge/body grab — the primary drag draws a new ROI instead.
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        assert_eq!(primary_drag_gestures(mode), (false, false, false));
        assert!(!mode_hovers_items(mode));
        // Other modes still allow marker drag.
        assert!(mode_hovers_items(PlotInteractionMode::Select));
        assert!(mode_hovers_items(PlotInteractionMode::Zoom));
    }

    #[test]
    fn roi_create_draws_no_first_interaction_rubber_band() {
        // silx `RegionOfInterest.showFirstInteractionShape()` is False for every
        // ROI class, so `setInteractiveMode(color=None)` hides the draw preview:
        // only the ROI being created is shown, never the selection area.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        // The selection area draws in the zoom colour, by default the
        // foreground the chrome is drawn in: give it one of its own.
        let selection = egui::Color32::from_rgb(1, 2, 3);
        plot.zoom_color = Some(selection.into());
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Polygon);
        let screen = egui::vec2(200.0, 200.0);
        let (_r, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(30.0, 30.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, a));
        let b = area.center() + egui::vec2(30.0, 10.0);
        let colors = frame_stroke_colors(&ctx, &mut plot, mode, move_to(screen, b));
        assert!(
            !colors.contains(&selection),
            "selection-area outline painted: {colors:?}"
        );
    }

    #[test]
    fn roi_create_point_single_click_appends_roi() {
        // A Point ROI finishes on a single click (no drag): one new Roi::Point.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Point);
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let click_px = area.center();

        // Press then release form a single egui click; the Point ROI finishes
        // on the click. egui collapses press/drag/click frames unpredictably in
        // the headless harness, so assert on the click as a whole rather than on
        // one specific frame.
        let (press_resp, _a) = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, click_px));
        let (release_resp, _a) =
            run_mode_frame(&ctx, &mut plot, mode, release_at(screen, click_px));

        // Exactly one Point ROI was created, and its create index (0) was
        // reported exactly once across the click's frames — this catches both a
        // missing report and a double-create (re-fire on both frames).
        assert_eq!(plot.rois.len(), 1);
        assert!(matches!(
            plot.rois[0].roi,
            crate::core::roi::Roi::Point { .. }
        ));
        let reported: Vec<usize> = [press_resp.roi_created, release_resp.roi_created]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(
            reported,
            vec![0],
            "create index reported exactly once on the finishing frame"
        );
    }

    #[test]
    fn roi_create_line_drag_appends_roi_and_rearms() {
        // A Line ROI drag (press, move, release) appends one Roi::Line and the
        // DrawState re-arms so a second drag appends another (continuous mode).
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);

        // First drag.
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let (resp1, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
        assert_eq!(plot.rois.len(), 1);
        assert!(matches!(
            plot.rois[0].roi,
            crate::core::roi::Roi::Line { .. }
        ));
        assert_eq!(resp1.roi_created, Some(0));

        // Second drag: the DrawState re-armed, so a fresh Line is appended.
        let c = area.center() + egui::vec2(30.0, -10.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, area.center()));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, c));
        let (resp2, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, c));
        assert_eq!(plot.rois.len(), 2);
        assert_eq!(resp2.roi_created, Some(1));
    }

    fn run_limited_frame(
        ctx: &egui::Context,
        plot: &mut Plot,
        limits: RoiLimits,
        raw: egui::RawInput,
    ) -> (PlotResponse, Rect) {
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let mut captured = None;
        let _ = ctx.run_headless(raw, |ui| {
            let resp = PlotView::new()
                .with_roi_limits(limits)
                .show_with_interaction(ui, plot, mode);
            let area = resp.transform.area;
            captured = Some((resp, area));
        });
        captured.expect("ui ran")
    }

    /// Draw one line ROI across the plot, offset by `dy` pixels.
    fn draw_line(ctx: &egui::Context, plot: &mut Plot, limits: RoiLimits, dy: f32) -> PlotResponse {
        let screen = egui::vec2(200.0, 200.0);
        let (_, area) = run_limited_frame(ctx, plot, limits, screen_input(screen));
        let a = area.center() + egui::vec2(-20.0, dy);
        let b = area.center() + egui::vec2(20.0, dy);
        let _ = run_limited_frame(ctx, plot, limits, press_at(screen, a));
        // The ROI is created, and the displaced ones removed, on the first draw
        // event.
        let _ = run_limited_frame(ctx, plot, limits, move_to(screen, b));
        run_limited_frame(ctx, plot, limits, release_at(screen, b)).0
    }

    #[test]
    fn max_rois_zero_is_unrepresentable() {
        assert_eq!(std::num::NonZeroUsize::new(0), None);
        assert_eq!(RoiLimits::default().max_rois(), None);
        assert_eq!(
            RoiLimits::default().with_max_rois(Some(nz(3))).max_rois(),
            Some(nz(3))
        );
    }

    fn nz(n: usize) -> std::num::NonZeroUsize {
        std::num::NonZeroUsize::new(n).expect("non-zero")
    }

    #[test]
    fn max_rois_replaces_the_previous_roi_instead_of_adding() {
        // silx `__added` (tools/roi.py:1107-1111): beyond max, the ROI before
        // the new one is removed ("redo last one").
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let limits = RoiLimits::default().with_max_rois(Some(nz(2)));
        let _ = draw_line(&ctx, &mut plot, limits, -30.0);
        let _ = draw_line(&ctx, &mut plot, limits, 0.0);
        let first = plot.rois[0].roi.clone();
        let second = plot.rois[1].roi.clone();
        let resp = draw_line(&ctx, &mut plot, limits, 30.0);
        assert_eq!(plot.rois.len(), 2);
        assert_eq!(plot.rois[0].roi, first, "earlier ROIs are kept");
        assert_ne!(plot.rois[1].roi, second, "the last one is redone");
        assert_eq!(resp.roi_created, Some(1));
    }

    #[test]
    fn the_first_draw_event_removes_the_roi_it_displaces() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let limits = RoiLimits::default().with_max_rois(Some(nz(1)));
        let _ = draw_line(&ctx, &mut plot, limits, -30.0);
        let screen = egui::vec2(200.0, 200.0);
        let (_, area) = run_limited_frame(&ctx, &mut plot, limits, screen_input(screen));
        let a = area.center() + egui::vec2(-20.0, 30.0);
        let b = area.center() + egui::vec2(20.0, 30.0);
        let _ = run_limited_frame(&ctx, &mut plot, limits, press_at(screen, a));
        let (started, _) = run_limited_frame(&ctx, &mut plot, limits, move_to(screen, b));
        assert_eq!(plot.rois.len(), 1);
        assert_eq!(started.roi_creation_started, Some(0));
        let displaced: Vec<_> = started
            .roi_displaced
            .iter()
            .map(|r| (r.index, r.was_current))
            .collect();
        assert_eq!(displaced, [(0, false)]);
        let (resp, _) = run_limited_frame(&ctx, &mut plot, limits, release_at(screen, b));
        assert_eq!(resp.roi_created, Some(0));
        assert!(!resp.roi_session_finished, "Enter mode waits for the key");
    }

    #[test]
    fn auto_validation_ends_the_session_at_max_rois_but_enter_does_not() {
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let auto = RoiLimits::default()
            .with_max_rois(Some(nz(1)))
            .with_validation_mode(RoiValidationMode::Auto);
        let resp = draw_line(&ctx, &mut plot, auto, 0.0);
        assert!(resp.roi_session_finished);

        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let enter = auto.with_validation_mode(RoiValidationMode::Enter);
        let resp = draw_line(&ctx, &mut plot, enter, 0.0);
        assert!(!resp.roi_session_finished, "ENTER waits for the key");
    }

    #[test]
    fn enter_ends_the_session_only_in_enter_modes() {
        for (mode, ends) in [
            (RoiValidationMode::Enter, true),
            (RoiValidationMode::AutoEnter, true),
            (RoiValidationMode::Auto, false),
            (RoiValidationMode::None, false),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let limits = RoiLimits::default().with_validation_mode(mode);
            let mut raw = screen_input(egui::vec2(200.0, 200.0));
            raw.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let (resp, _) = run_limited_frame(&ctx, &mut plot, limits, raw);
            assert_eq!(resp.roi_session_finished, ends, "{mode:?}");
        }
    }

    // silx `eventFilter` binds Return/Enter to `quit()` alone, in the `ENTER` /
    // `AUTO_ENTER` modes (tools/roi.py:1074-1087): it never closes the polygon.
    #[test]
    fn enter_abandons_the_polygon_in_progress() {
        for (mode, ends) in [
            (RoiValidationMode::Enter, true),
            (RoiValidationMode::AutoEnter, true),
            (RoiValidationMode::Auto, false),
            (RoiValidationMode::None, false),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let limits = RoiLimits::default().with_validation_mode(mode);
            let frame = |plot: &mut Plot, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    events,
                    ..screen_input(egui::vec2(400.0, 300.0))
                };
                let mut out = None;
                let _ = ctx.run_headless(raw, |ui| {
                    let resp = PlotView::new()
                        .with_roi_limits(limits)
                        .show_with_interaction(
                            ui,
                            plot,
                            PlotInteractionMode::RoiCreate(RoiDrawKind::Polygon),
                        );
                    let enter_left = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    out = Some((resp, enter_left));
                });
                out.expect("ui ran")
            };
            let _ = frame(&mut plot, Vec::new());
            for pos in [
                egui::pos2(100.0, 100.0),
                egui::pos2(250.0, 100.0),
                egui::pos2(250.0, 200.0),
            ] {
                for events in click_events(pos) {
                    let _ = frame(&mut plot, events);
                }
            }
            let enter = egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            let (resp, enter_left) = frame(&mut plot, vec![enter]);
            let finished = resp
                .draw_events
                .iter()
                .any(|e| matches!(e, interaction::DrawEvent::Finished { .. }));
            assert!(!finished, "{mode:?}: {:?}", resp.draw_events);
            assert_eq!(resp.roi_created, None, "{mode:?}");
            assert_eq!(resp.roi_session_finished, ends, "{mode:?}");
            assert_eq!(enter_left, !ends, "{mode:?}: only a bound key is consumed");
            // silx `__roiInteractiveModeEnded`: the ended session's ROI goes.
            assert_eq!(plot.rois.is_empty(), ends, "{mode:?}");

            // The polygon is still there to close only where Enter is not bound.
            let id = resp.response.id;
            ctx.data_mut(|d| d.insert_temp(close_polygon_id(id), true));
            let (resp, _) = frame(&mut plot, Vec::new());
            assert_eq!(resp.roi_created.is_some(), !ends, "{mode:?}");
        }
    }

    // The keys are read from the raw input, which the modal shield over the
    // widgets does not cover.
    #[test]
    fn a_modal_dialog_keeps_the_roi_keys() {
        for (key, modifiers) in [
            (egui::Key::Enter, egui::Modifiers::NONE),
            (egui::Key::Delete, egui::Modifiers::NONE),
            (egui::Key::Backspace, egui::Modifiers::NONE),
            (egui::Key::Z, egui::Modifiers::COMMAND),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.add_roi(ManagedRoi::new(Roi::Point { x: 1.0, y: 1.0 }));
            let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Point);
            let limits = RoiLimits::default().with_validation_mode(RoiValidationMode::Enter);
            let dialog = crate::widget::detached::Modal::open();
            let mut frame = |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    events,
                    ..screen_input(egui::vec2(400.0, 300.0))
                };
                let mut out = None;
                let _ = ctx.run_headless(raw, |ui| {
                    let response = PlotView::new()
                        .with_roi_limits(limits)
                        .show_with_interaction(ui, &mut plot, mode);
                    let id = egui::Id::unique("dialog");
                    let size = egui::vec2(100.0, 50.0);
                    crate::widget::detached::show_modal_detached(
                        ui.ctx(),
                        dialog.id(),
                        id,
                        "Dialog",
                        size,
                        None,
                        |_| {},
                    );
                    let kept = ui.input(|i| i.key_pressed(key));
                    out = Some((response, kept));
                });
                out.expect("ui ran")
            };
            frame(Vec::new());
            let (resp, kept) = frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
            assert!(!resp.roi_session_finished, "{key:?}");
            assert_eq!(resp.roi_removed, None, "{key:?}");
            assert!(kept, "{key:?} is left to the dialog");
        }
    }

    #[test]
    fn creation_message_follows_max_rois_and_enter_prompt() {
        // silx `__updateMessage` (tools/roi.py:1156-1170).
        let kind = RoiDrawKind::Rect;
        let m = |max, mode, n| {
            PlotInteractionMode::RoiCreate(kind).roi_creation_message_with(
                n,
                RoiLimits::default()
                    .with_max_rois(max)
                    .with_validation_mode(mode),
            )
        };
        assert_eq!(
            m(None, RoiValidationMode::Enter, 3).unwrap(),
            format!("Select {}s (3 selected)", kind.short_name())
        );
        assert_eq!(
            m(Some(nz(1)), RoiValidationMode::None, 0).unwrap(),
            format!("Select a {}", kind.short_name())
        );
        assert_eq!(
            m(Some(nz(3)), RoiValidationMode::None, 1).unwrap(),
            format!("Select 1/3 {}s", kind.short_name())
        );
        assert_eq!(
            m(Some(nz(3)), RoiValidationMode::Enter, 3).unwrap(),
            format!("Select 3/3 {}s - Press Enter to confirm", kind.short_name())
        );
        assert_eq!(
            m(Some(nz(3)), RoiValidationMode::AutoEnter, 3).unwrap(),
            format!("Select 3/3 {}s", kind.short_name())
        );
    }

    #[test]
    fn roi_create_preview_surfaced_mid_drag() {
        // silx `_handleInteraction`: the ROI is created by the first drawing
        // progress and stays live (being created) until the draw finishes.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let (mid, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        assert_eq!(plot.rois.len(), 1);
        assert!(plot.rois[0].is_being_created());
        assert_eq!(mid.roi_creation_started, Some(0));
        assert_eq!(mid.roi_created, None);
        let drawn = plot.rois[0].roi.clone();

        let c = b + egui::vec2(10.0, 10.0);
        let (more, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, c));
        assert_eq!(more.roi_creation_started, None, "created once");
        assert_ne!(plot.rois[0].roi, drawn, "the ROI follows the drag");

        let (end, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, c));
        assert_eq!(plot.rois.len(), 1);
        assert!(!plot.rois[0].is_being_created());
        assert_eq!(end.roi_created, Some(0));
    }

    #[test]
    fn a_drawn_roi_stays_non_editable_until_the_host_asks() {
        // silx `CreateRoiModeAction.initRoi`/`finalizeRoi` are empty; the
        // host calls `setEditable` itself.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
        assert_eq!(plot.rois.len(), 1);
        assert!(!plot.rois[0].editable);
    }

    #[test]
    fn roi_create_surfaces_draw_event_progress_then_finished() {
        // RoiCreate routes the draw state machine's events onto
        // PlotResponse.draw_events: InProgress while dragging (silx
        // drawingProgress), Finished on release (silx drawingFinished), the
        // latter on the same frame as roi_created.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let (mid, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        assert!(
            matches!(
                mid.draw_events.last(),
                Some(interaction::DrawEvent::InProgress { .. })
            ),
            "drawingProgress surfaced mid-drag: {:?}",
            mid.draw_events
        );

        let (end, _) = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
        assert!(
            matches!(
                end.draw_events.last(),
                Some(interaction::DrawEvent::Finished { .. })
            ),
            "drawingFinished surfaced on release: {:?}",
            end.draw_events
        );
        // The finished draw also created the ROI on the same frame.
        assert_eq!(end.roi_created, Some(0));
    }

    #[test]
    fn roi_create_surfaces_every_draw_event_of_a_frame() {
        // One frame carrying a polygon click and a move: the draw state answers
        // the release and the move with an event each, and RoiCreate must
        // surface both on `draw_events`.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Polygon);
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center();
        let mut raw = press_at(screen, a);
        raw.events.push(egui::Event::PointerButton {
            pos: a,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        raw.events
            .push(egui::Event::PointerMoved(a + egui::vec2(20.0, 10.0)));
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, raw);
        assert_eq!(resp.draw_events.len(), 2, "{:?}", resp.draw_events);
    }

    #[test]
    fn box_zoom_rubber_band_commits_only_on_release() {
        // A primary drag in Zoom mode paints the box-zoom rubber band every
        // frame (now through the shared selection overlay, silx Zoom
        // fill="none"), but commits the zoom only on release: mid-drag the view
        // is unchanged; release narrows it to the selected region. Drives the
        // render path with FillMode::None to guard against a regression there.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let before = plot.limits;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        // Mid-drag: rubber band renders this frame; the view must not commit yet.
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        assert_eq!(plot.limits, before, "box zoom must not commit mid-drag");

        // Release commits the box zoom, narrowing the x/y spans.
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            x1 - x0 < before.1 - before.0 && y1 - y0 < before.3 - before.2,
            "box zoom narrows the view on release: {:?} -> {:?}",
            before,
            plot.limits
        );
    }

    #[test]
    fn box_zoom_keep_aspect_ignores_disabled_axes() {
        // silx `_getAxesExtent` applies the disabled-axes substitution only
        // when keep-aspect is OFF (PlotInteraction.py:390-397): with
        // keep-aspect on, a box zoom narrows both axes even when the flags
        // disable them.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(false, false, false));
        plot.keep_aspect = true;
        let before = plot.limits;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            x1 - x0 < before.1 - before.0 && y1 - y0 < before.3 - before.2,
            "keep-aspect box zoom narrows both axes: {:?} -> {:?}",
            before,
            plot.limits
        );
    }

    #[test]
    fn box_zoom_keep_aspect_extends_the_box_to_the_plot_ratio() {
        // silx `Zoom._getAxesExtent` widens the pixel box to the plot's aspect
        // before converting it, so a tall narrow box keeps its full height.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.keep_aspect = true;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(300.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let view = plot.transform(area);
        let a = area.center() - egui::vec2(10.0, 40.0);
        let b = area.center() + egui::vec2(10.0, 40.0);
        let (_, ya) = view.pixel_to_data(a);
        let (_, yb) = view.pixel_to_data(b);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            ((y1 - y0) - (ya - yb).abs()).abs() < 1e-6,
            "{:?}",
            plot.limits
        );
        let ratio = area.width() as f64 / area.height() as f64;
        assert!(
            ((x1 - x0) / (y1 - y0) - ratio).abs() < 1e-6,
            "{:?}",
            plot.limits
        );
    }

    #[test]
    fn keep_aspect_keeps_the_pinned_axis_while_the_gutters_grow() {
        // Wider y labels grow the titled left gutter: the data area changes
        // with no resize, and the axis the caller set stays as set.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.keep_aspect = true;
        plot.y_label = Some("Counts".into());
        let screen = egui::vec2(400.0, 300.0);
        let (_, before) = run_frame(&ctx, &mut plot, screen_input(screen));
        let (x0, x1, ..) = plot.limits;
        plot.set_axis_limits(
            (x0, x1, -1e5, 1e5),
            plot.y2,
            crate::core::transform::KeepDim::Y,
        );
        for _ in 0..3 {
            let (_, area) = run_frame(&ctx, &mut plot, screen_input(screen));
            assert_ne!(area, before, "the gutter grows");
        }
        assert_eq!((plot.limits.2, plot.limits.3), (-1e5, 1e5));
    }

    #[test]
    fn zoom_back_keep_aspect_contains_the_view_after_a_resize() {
        // silx `ZoomBackAction` goes through `setLimits`, which only ever
        // grows a range to the plot ratio (PlotWidget.py:2785-2805).
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.keep_aspect = true;
        let mode = PlotInteractionMode::Zoom;
        let narrow = egui::vec2(200.0, 400.0);
        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(narrow));
        let before = plot.limits;
        let a = area.center() - egui::vec2(20.0, 40.0);
        let b = area.center() + egui::vec2(20.0, 40.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(narrow, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(narrow, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(narrow, b));
        assert_ne!(plot.limits, before);

        let wide = egui::vec2(800.0, 400.0);
        let (_r1, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(wide));
        assert!(PlotView::new().zoom_back(&mut plot));
        let (x0, x1, y0, y1) = plot.limits;
        let eps = 1e-9;
        assert!(
            x0 <= before.0 + eps
                && x1 >= before.1 - eps
                && y0 <= before.2 + eps
                && y1 >= before.3 - eps,
            "{:?} does not contain {before:?}",
            plot.limits
        );
        let ratio = area.width() as f64 / area.height() as f64;
        assert!(
            ((x1 - x0) / (y1 - y0) - ratio).abs() < 1e-6,
            "{:?}",
            plot.limits
        );
    }

    #[test]
    fn box_zoom_log_y2_reads_a_non_positive_limit_as_one() {
        // A switch to log leaves the right range alone; silx displays a limit
        // without a logarithm as 10^0 (GLPlotFrame.py:668-669).
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 1.0, 100.0);
        plot.y2 = (-5.0, 100.0);
        plot.set_y_scale(Scale::Log10);
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - area.size() / 4.0;
        let b = area.center() + area.size() / 4.0;
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        let (lo, hi) = plot.y2;
        assert!(
            (lo.log10() - 0.5).abs() < 0.05 && (hi.log10() - 1.5).abs() < 0.05,
            "{:?}",
            plot.y2
        );
    }

    #[test]
    fn box_zoom_log_axis_with_aspect_flag_keeps_disabled_axis() {
        // The aspect lock is off on a log axis (silx isKeepDataAspectRatio),
        // so the disabled-axes substitution applies despite the raw flag.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (1.0, 100.0, 1.0, 100.0);
        plot.set_x_scale(Scale::Log10);
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, false, false));
        plot.keep_aspect = true;
        let before = plot.limits;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            x1 / x0 < before.1 / before.0,
            "x narrowed: {:?}",
            plot.limits
        );
        assert_eq!((y0, y1), (before.2, before.3), "disabled Y kept");
    }

    #[test]
    fn box_zoom_y2_flag_is_independent_of_the_left_y_flag() {
        // silx `_getAxesExtent` substitutes the full plot bounds per axis:
        // `yaxis` for the left range, `y2axis` for the right range.
        for (flags, left_zooms, right_zooms) in [
            (EnabledAxes::new(true, false, true), false, true),
            (EnabledAxes::new(true, true, false), true, false),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.y2 = (0.0, 100.0);
            plot.set_zoom_enabled_axes(flags);
            let mode = PlotInteractionMode::Zoom;
            let screen = egui::vec2(200.0, 200.0);
            let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let a = area.center() - egui::vec2(20.0, 20.0);
            let b = area.center() + egui::vec2(20.0, 20.0);
            let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
            let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
            let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));
            let (_, _, y0, y1) = plot.limits;
            assert_eq!(y1 - y0 < 10.0, left_zooms, "{flags:?} {:?}", plot.limits);
            let (lo, hi) = plot.y2;
            assert_eq!(hi - lo < 100.0, right_zooms, "{flags:?} {:?}", plot.y2);
        }
    }

    /// Strokes painted mid box-zoom drag at one quarter of the zoom colour's
    /// alpha — silx's extra "zoomedArea" outline (`Zoom.drag`,
    /// PlotInteraction.py:402-433).
    fn zoomed_area_strokes_mid_drag(plot: &mut Plot) -> usize {
        let ctx = egui::Context::default();
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, plot, mode, press_at(screen, a));
        let colors = frame_stroke_colors(&ctx, plot, mode, move_to(screen, b));
        let zoom = plot
            .zoom_color
            .expect("zoom colour")
            .resolve(plot.data_foreground());
        let quarter = crate::core::color::scale_alpha(zoom, 0.25);
        colors.iter().filter(|c| **c == quarter).count()
    }

    /// Strokes of `color` painted mid box-zoom drag beyond those of the idle
    /// frame, whose black axes would otherwise hide a black band.
    fn rubber_band_strokes(plot: &mut Plot, color: egui::Color32) -> usize {
        let ctx = egui::Context::default();
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);
        let (_r0, area) = run_mode_frame(&ctx, plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let count = |cs: Vec<egui::Color32>| cs.iter().filter(|c| **c == color).count();
        let idle = count(frame_stroke_colors(&ctx, plot, mode, screen_input(screen)));
        let _ = run_mode_frame(&ctx, plot, mode, press_at(screen, a));
        let drag = count(frame_stroke_colors(&ctx, plot, mode, move_to(screen, b)));
        drag.saturating_sub(idle)
    }

    #[test]
    fn box_zoom_rubber_band_uses_the_silx_zoom_colour() {
        // silx `setInteractiveMode(color="black")`: unset, black on a white
        // plot; `color=None` draws no area.
        let black = egui::Color32::BLACK;
        let red = egui::Color32::from_rgb(200, 0, 0);
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        assert_eq!(plot.zoom_color, Some(crate::core::color::ItemColor::UNSET));
        assert!(rubber_band_strokes(&mut plot, black) > 0);

        plot.zoom_color = Some(red.into());
        assert!(rubber_band_strokes(&mut plot, red) > 0);

        plot.zoom_color = None;
        assert_eq!(rubber_band_strokes(&mut plot, red), 0);
        assert_eq!(rubber_band_strokes(&mut plot, black), 0);
    }

    #[test]
    fn box_zoom_drag_outlines_the_zoomed_area_when_an_axis_is_disabled() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        assert_eq!(zoomed_area_strokes_mid_drag(&mut plot), 0, "all axes on");

        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(false, true, true));
        assert_ne!(zoomed_area_strokes_mid_drag(&mut plot), 0, "x off");

        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.keep_aspect = true;
        assert_ne!(zoomed_area_strokes_mid_drag(&mut plot), 0, "keep aspect");
    }

    #[test]
    fn box_zoom_drag_zoomed_area_spans_the_left_axis_only_when_y2_is_visible_and_off() {
        // silx `Zoom.drag`: with the right axis visible and y2 disabled the
        // zoomed area is drawn full height even though the left Y is enabled.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        assert_eq!(zoomed_area_strokes_mid_drag(&mut plot), 0, "all on");
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, true, false));
        assert_ne!(zoomed_area_strokes_mid_drag(&mut plot), 0, "y2 off");
    }

    #[test]
    fn box_zoom_disabled_axis_keeps_current_range() {
        // With keep-aspect off the zoom-enabled flags apply to a box zoom
        // (silx `_getAxesExtent`): Y disabled keeps the current Y range.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.set_zoom_enabled_axes(EnabledAxes::new(true, false, false));
        let before = plot.limits;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            x1 - x0 < before.1 - before.0,
            "X narrows: {:?}",
            plot.limits
        );
        assert_eq!((y0, y1), (0.0, 10.0), "disabled Y keeps its range");
    }

    #[test]
    fn box_zoom_zooms_right_axis_over_the_same_pixel_span() {
        // silx `Zoom._zoom` calls setLimits with y2min/y2max taken from the
        // same pixel span (PlotInteraction.py:418-433): the right axis follows.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y2 = (0.0, 100.0);
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(20.0, 20.0);
        let b = area.center() + egui::vec2(20.0, 20.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        let (_, _, y0, y1) = plot.limits;
        let (r0, r1) = plot.y2;
        // y2 spans 10x the left range, so the zoomed ranges keep that ratio.
        assert!(
            (r0 - 10.0 * y0).abs() < 1e-6 && (r1 - 10.0 * y1).abs() < 1e-6,
            "left {:?} right {:?}",
            (y0, y1),
            (r0, r1)
        );
    }

    #[test]
    fn box_zoom_rejects_drag_below_surface_threshold() {
        // silx Zoom.endDrag accepts only when the dragged rectangle's pixel
        // area reaches SURFACE_THRESHOLD = 5 (PlotInteraction.py:363,
        // :490-498). A purely horizontal 20 px drag (zero area) must do
        // nothing — no zoom, no collapsed-Y repair, no history push.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let before = plot.limits;
        let mode = PlotInteractionMode::Zoom;
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let a = area.center() - egui::vec2(10.0, 0.0);
        let b = area.center() + egui::vec2(10.0, 0.0);
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, a));
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b));
        let _ = run_mode_frame(&ctx, &mut plot, mode, release_at(screen, b));

        assert_eq!(plot.limits, before, "zero-area drag must be rejected");
        assert_eq!(plot.limits_history_len(), 0, "no history push either");
    }

    /// Device pixels, from `frame`'s top-left, of the hatch mesh painted for
    /// `fill` over the [`HATCH_TRI`] triangle.
    fn hatch_pixels_painted(
        fill: interaction::FillMode,
        ppp: f32,
        frame: Rect,
    ) -> std::collections::BTreeSet<(i32, i32)> {
        let ctx = egui::Context::default();
        let mut raw = screen_input(egui::vec2(300.0, 300.0));
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(ppp);
        let tri = HATCH_TRI.map(|(x, y)| frame.min + egui::vec2(x, y));
        let color = egui::Color32::from_rgb(10, 20, 30);
        let out = ctx.run_headless(raw, |ui| {
            draw_selection_polygon(ui.painter(), frame, &tri, true, fill, color);
        });
        let mut lit = std::collections::BTreeSet::new();
        for c in &out.shapes {
            let egui::Shape::Mesh(mesh) = &c.shape else {
                continue;
            };
            for quad in mesh.vertices.chunks(4) {
                if quad[0].color != color {
                    continue;
                }
                let mut r = Rect::NOTHING;
                quad.iter().for_each(|v| r.extend_with(v.pos));
                let min = (r.min - frame.min) * ppp;
                assert!(
                    (r.size() * ppp - egui::Vec2::splat(1.0)).length() < 1e-3,
                    "{r:?}"
                );
                lit.insert((min.x.round() as i32, min.y.round() as i32));
            }
        }
        lit
    }

    const HATCH_TRI: [(f32, f32); 3] = [(50.0, 50.0), (250.0, 50.0), (50.0, 250.0)];

    fn hatch_frame(at: Pos2) -> Rect {
        Rect::from_min_size(at, egui::vec2(300.0, 295.0))
    }

    #[test]
    fn hatch_lights_the_pixels_silx_does() {
        // silx keeps the fragments with `mod(gl_FragCoord.x - gl_FragCoord.y,
        // 20) == 0`, y up from the widget's bottom: whole, unfeathered pixels.
        for ppp in [1.0_f32, 2.0] {
            let frame = hatch_frame(Pos2::ZERO);
            let height = (frame.height() * ppp) as i32;
            let (near, sum) = ((50.0 * ppp) as i32, (300.0 * ppp) as i32);
            let want: std::collections::BTreeSet<_> = (near..sum)
                .flat_map(|x| (near..sum).map(move |y| (x, y)))
                .filter(|&(x, y)| x + y + 1 < sum && (x + y - (height - 1)) % 20 == 0)
                .collect();
            let got = hatch_pixels_painted(interaction::FillMode::Hatch, ppp, frame);
            assert_eq!(got, want, "ppp {ppp}");
        }
    }

    #[test]
    fn hatch_is_anchored_to_the_widget_not_the_screen() {
        for ppp in [1.0_f32, 2.0] {
            let at =
                |o: Pos2| hatch_pixels_painted(interaction::FillMode::Hatch, ppp, hatch_frame(o));
            assert_eq!(at(Pos2::ZERO), at(Pos2::new(7.0, 12.0)), "ppp {ppp}");
        }
    }

    /// Extent of the dashes a draw frame paints in the rubber-band colour.
    fn rubber_band_extent(
        ctx: &egui::Context,
        plot: &mut Plot,
        draw: &mut interaction::DrawState,
        raw: egui::RawInput,
    ) -> (Rect, Rect) {
        let color = egui::Color32::from_rgb(200, 10, 20);
        let style = interaction::SelectionStyle::new(interaction::FillMode::None, color);
        let mut area = Rect::NOTHING;
        let out = ctx.run_headless(raw, |ui| {
            let resp = PlotView::new().show_with_draw(ui, plot, draw, style);
            area = resp.plot.transform.area;
        });
        let mut extent = Rect::NOTHING;
        let mut stack: Vec<&egui::Shape> = out.shapes.iter().map(|c| &c.shape).collect();
        while let Some(shape) = stack.pop() {
            match shape {
                egui::Shape::Vec(v) => stack.extend(v),
                egui::Shape::LineSegment { points, stroke } if stroke.color == color => {
                    points.iter().for_each(|&p| extent.extend_with(p));
                }
                _ => {}
            }
        }
        (extent, area)
    }

    #[test]
    fn hline_and_vline_rubber_bands_cross_the_data_area() {
        // silx `SelectHLine._hLine` / `SelectVLine._vLine`: from one edge of the
        // plot area to the other through the pointer.
        for mode in [interaction::DrawMode::HLine, interaction::DrawMode::VLine] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(mode);
            let screen = egui::vec2(200.0, 200.0);
            let (_, area) = rubber_band_extent(&ctx, &mut plot, &mut draw, screen_input(screen));
            let p = area.center() + egui::vec2(11.0, 7.0);
            let (got, area) = rubber_band_extent(&ctx, &mut plot, &mut draw, press_at(screen, p));
            let (lo, hi) = if mode == interaction::DrawMode::HLine {
                (Pos2::new(area.left(), p.y), Pos2::new(area.right(), p.y))
            } else {
                (Pos2::new(p.x, area.top()), Pos2::new(p.x, area.bottom()))
            };
            // The last dash may stop short of the far edge by one period.
            assert!(got.min.distance(lo) < 0.5, "{mode:?} {got:?} {area:?}");
            assert!(got.max.distance(hi) < 12.0, "{mode:?} {got:?} {area:?}");
        }
    }

    #[test]
    fn a_two_point_rubber_band_stays_between_pointer_events() {
        // silx `setSelectionArea` keeps the area as plot items, so a repaint
        // that carries no pointer event (live data) still shows it.
        for mode in [
            interaction::DrawMode::Rectangle,
            interaction::DrawMode::Ellipse,
            interaction::DrawMode::Line,
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mut draw = interaction::DrawState::new(mode);
            let screen = egui::vec2(200.0, 200.0);
            let mut frame = |raw| rubber_band_extent(&ctx, &mut plot, &mut draw, raw);
            let (_, area) = frame(screen_input(screen));
            let a = area.center() - egui::vec2(20.0, 15.0);
            let b = area.center() + egui::vec2(20.0, 15.0);
            let (pressed, _) = frame(press_at(screen, a));
            assert!(!pressed.is_positive(), "{mode:?} before the drag");
            let (moved, _) = frame(move_to(screen, b));
            assert!(moved.is_positive(), "{mode:?} on the move");
            let (held, _) = frame(screen_input(screen));
            assert_eq!(held, moved, "{mode:?} held still");
        }
    }

    #[test]
    fn solid_fill_renders_as_hatch_like_silx() {
        // silx maps every `fill != "none"` to hatch, so "solid" is hatched too.
        let f = hatch_frame(Pos2::ZERO);
        let solid = hatch_pixels_painted(interaction::FillMode::Solid, 1.0, f);
        let hatch = hatch_pixels_painted(interaction::FillMode::Hatch, 1.0, f);
        assert!(!solid.is_empty());
        assert_eq!(solid, hatch);
    }

    #[test]
    fn polygon_first_point_is_a_translucent_circle_marker() {
        // silx `updateFirstPoint`: an "o" marker (15 pt = 20 px at 96 dpi) at
        // the first vertex, colour (r, g, b, 0.5).
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let (r0, _area) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Zoom,
            screen_input(egui::vec2(200.0, 200.0)),
        );
        let t = r0.transform;
        let mut draw = interaction::DrawState::new(interaction::DrawMode::Polygon);
        let first = Pos2::new(60.0, 70.0);
        let input = interaction::DrawInput::from_pixel(&t, first);
        draw.on_press(input);
        draw.on_release(input);
        let out = ctx.run_headless(screen_input(egui::vec2(200.0, 200.0)), |ui| {
            paint_draw_preview(
                ui.painter(),
                Rect::NOTHING,
                &t,
                &draw,
                interaction::FillMode::Hatch,
                egui::Color32::from_rgb(200, 0, 0),
            );
        });
        fn circles(s: &egui::Shape, out: &mut Vec<egui::epaint::CircleShape>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| circles(s, out)),
                egui::Shape::Circle(c) => out.push(*c),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for c in &out.shapes {
            circles(&c.shape, &mut found);
        }
        assert_eq!(found.len(), 1, "{found:?}");
        let c = &found[0];
        let centre = t.data_to_pixel(input.data.0, input.data.1);
        assert!((c.center - centre).length() < 1e-3);
        assert!((c.radius - 10.0).abs() < 1e-3, "radius {}", c.radius);
        assert_eq!(
            c.fill,
            egui::Color32::from_rgba_unmultiplied(200, 0, 0, 128)
        );
    }

    #[test]
    fn select_mode_body_drag_leaves_a_non_editable_roi_alone() {
        // silx `setEditable(False)` (_roi_base.py:414): no handles, no drag.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mut m = ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (1.0, 9.0),
            y: (1.0, 9.0),
        });
        m.editable = false;
        let before = m.roi.clone();
        plot.add_roi(m);
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);
        let (_, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let c = area.center();
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, c + egui::vec2(8.0, 8.0)),
        );
        let (resp, _) = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, c + egui::vec2(18.0, -2.0)),
        );
        assert_eq!(resp.roi_changed, None);
        assert_eq!(plot.rois[0].roi, before);
    }

    #[test]
    fn select_mode_body_drag_translates_roi() {
        // In Select mode, a primary drag that starts inside an ROI body (away
        // from any handle) translates the whole ROI by the drag delta. The grab
        // anchors when egui's drag_started fires; the rect then translates by the
        // data delta of each subsequent move. To keep the test independent of
        // exactly which frame egui starts the drag, the rect is captured AFTER
        // the grab is established (post first move) and compared after one more
        // move, asserting the displacement equals the cursor data delta.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        // A big rect (data x[1,9] y[1,9]) so the body interior is generous and
        // the cursor stays well clear of the corner handles throughout.
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (1.0, 9.0),
            y: (1.0, 9.0),
        }));
        plot.rois[0].editable = true;
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);

        let (r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let t = r0.transform;
        let c = area.center();
        // Small in-body moves (all far from any edge): press, then two moves.
        let a_px = c + egui::vec2(8.0, 8.0);
        let b_px = c + egui::vec2(18.0, -2.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
        // First move: drag_started fires here at the latest; grab anchored.
        let _ = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, a_px));
        // Capture the rect with the grab established; the next move's data delta
        // is what the rect must shift by.
        let before = match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => (*x, *y),
            other => panic!("{other:?}"),
        };
        let a_data = t.pixel_to_data(a_px);
        let b_data = t.pixel_to_data(b_px);
        let (ddx, ddy) = (b_data.0 - a_data.0, b_data.1 - a_data.1);

        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, b_px));
        assert_eq!(resp.roi_changed, Some(0));
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => {
                // The whole rect translated by exactly the cursor data delta; no
                // edge moved independently (both bounds shift by the same amount).
                assert!((x.0 - (before.0.0 + ddx)).abs() < 1e-6, "x0 {x:?}");
                assert!((x.1 - (before.0.1 + ddx)).abs() < 1e-6, "x1 {x:?}");
                assert!((y.0 - (before.1.0 + ddy)).abs() < 1e-6, "y0 {y:?}");
                assert!((y.1 - (before.1.1 + ddy)).abs() < 1e-6, "y1 {y:?}");
                // A real shift occurred (the test would be vacuous otherwise).
                assert!(ddx.abs() > 1e-6 || ddy.abs() > 1e-6);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn primary_drag_starts_at_5_px_and_pans_from_the_press() {
        // silx ClickOrDrag: 5 px starts the drag (egui waits for > 6 px), and the
        // first drag step counts from the press position.
        let screen = egui::vec2(200.0, 200.0);
        let run = |dx: f32| {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let mode = PlotInteractionMode::Pan;
            let (_r, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let c = area.center();
            let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
            let _ = run_mode_frame(
                &ctx,
                &mut plot,
                mode,
                move_to(screen, c + egui::vec2(dx, 0.0)),
            );
            (plot.limits.0, area.width())
        };
        let (x0, w) = run(4.0);
        assert_eq!(x0, 0.0, "4 px is still a click");
        let (x0, _) = run(5.0);
        let want = -5.0 * 10.0 / f64::from(w);
        assert!((x0 - want).abs() < 1e-9, "{x0} vs {want}");
    }

    #[test]
    fn draggable_marker_drag_emits_started_moved_finished_triad() {
        // Silx beginDrag/drag/endDrag lifecycle for a draggable marker:
        // MarkerDragStarted (grab) → MarkerMoved×N → MarkerDragFinished (release).
        // The start fires on the same frame as the first move (the grab is also a
        // move), matching silx emitting the first markerMoving at begin.
        use crate::core::marker::Marker;
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);

        // Baseline frame to read the transform, then place a draggable marker at
        // the data point under the area center (so a press at the center picks it).
        let (r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let c = area.center();
        let (mx, my) = r0.transform.pixel_to_data(c);
        let mut marker = Marker::point(mx, my);
        marker.is_draggable = true;
        plot.add_marker(marker);
        plot.marker_handles.push(42);

        // Press on the marker, then move >6px so egui starts the drag: the grab
        // anchors and the first move applies on the same frame.
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
        let (r1, _) = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, c + egui::vec2(12.0, 9.0)),
        );
        assert_eq!(
            r1.marker_drag_started,
            Some(42),
            "drag start on the grab frame"
        );
        assert_eq!(
            r1.marker_moved,
            Some(42),
            "first markerMoving on the same frame as the grab"
        );
        assert_eq!(
            r1.marker_cursor,
            Some(c + egui::vec2(12.0, 9.0)),
            "markerMoving carries the cursor pixel"
        );
        assert_eq!(r1.marker_drag_finished, None);

        // A further move: moving feedback only, the start does not repeat.
        let (r2, _) = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, c + egui::vec2(24.0, 3.0)),
        );
        assert_eq!(r2.marker_drag_started, None, "start fires exactly once");
        assert_eq!(r2.marker_moved, Some(42));
        assert_eq!(r2.marker_drag_finished, None);

        // Release: drag finished, no move on the release frame.
        let (r3, _) = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            release_at(screen, c + egui::vec2(24.0, 3.0)),
        );
        assert_eq!(r3.marker_drag_finished, Some(42), "drag finish on release");
        assert_eq!(r3.marker_drag_started, None);
        assert_eq!(
            r3.marker_moved, None,
            "the release frame carries no markerMoving"
        );
    }

    /// silx's `_horizontalConstraint` pins x to the marker's x at each move
    /// (items/marker.py:286-287), not to its x when grabbed.
    #[test]
    fn constrained_drag_keeps_the_current_coordinate() {
        use crate::core::marker::{Marker, MarkerConstraint};
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let mode = PlotInteractionMode::Zoom;
        let (r0, area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let c = area.center();
        let (mx, my) = r0.transform.pixel_to_data(c);
        plot.add_marker(
            Marker::point(mx, my)
                .with_draggable(true)
                .with_constraint(MarkerConstraint::Horizontal),
        );
        plot.marker_handles.push(42);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, c));
        let step = move_to(screen, c + egui::vec2(12.0, 9.0));
        let _ = run_mode_frame(&ctx, &mut plot, mode, step);
        // The application moves the marker while it is held.
        plot.markers[0] = Marker::point(2.0, my)
            .with_draggable(true)
            .with_constraint(MarkerConstraint::Horizontal);
        let to = c + egui::vec2(24.0, 18.0);
        let (r, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, to));
        assert_eq!(r.marker_moved, Some(42));
        let want = (2.0, r.transform.pixel_to_data(to).1);
        assert_eq!(plot.markers[0].position(), want);
    }

    /// silx renders the crosshair after the overlay items, selection areas
    /// among them (BackendOpenGL.py:776-818).
    #[test]
    fn crosshair_is_drawn_over_the_selection_areas() {
        use crate::core::plot::GraphCursor;
        let cursor = egui::Color32::from_rgb(1, 250, 2);
        let zoom = egui::Color32::from_rgb(250, 1, 2);
        let preview = egui::Color32::from_rgb(2, 1, 250);
        let screen = egui::vec2(200.0, 200.0);
        for drawing in [false, true] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.crosshair = true;
            plot.crosshair_style = GraphCursor {
                color: cursor.into(),
                ..GraphCursor::default()
            };
            plot.zoom_color = Some(zoom.into());
            let mut draw = interaction::DrawState::new(interaction::DrawMode::Rectangle);
            let style = interaction::SelectionStyle::new(interaction::FillMode::None, preview);
            let mut frame = |plot: &mut Plot, raw| {
                let mut area = Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let view = PlotView::new();
                    area = if drawing {
                        view.show_with_draw(ui, plot, &mut draw, style)
                            .plot
                            .transform
                            .area
                    } else {
                        view.show(ui, plot).transform.area
                    };
                });
                (out, area)
            };
            let c = frame(&mut plot, screen_input(screen)).1.center();
            let _ = frame(&mut plot, press_at(screen, c));
            let to = c + egui::vec2(30.0, 20.0);
            let _ = frame(&mut plot, move_to(screen, to));
            let (out, _) = frame(&mut plot, move_to(screen, to));
            let colors: Vec<egui::Color32> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::LineSegment { stroke, .. } => Some(stroke.color),
                    _ => None,
                })
                .collect();
            let selection = if drawing { preview } else { zoom };
            let last = colors.iter().rposition(|&color| color == selection);
            let first = colors.iter().position(|&color| color == cursor);
            assert!(
                last.expect("selection drawn") < first.expect("crosshair drawn"),
                "drawing={drawing}: {colors:?}"
            );
        }
    }

    #[test]
    fn pan_mode_grabs_a_roi_edge_and_pans_elsewhere() {
        // silx PanAndSelect: a drag that starts on an ROI handle edits the ROI
        // (ItemsInteraction.beginDrag), any other drag pans.
        let mode = PlotInteractionMode::Pan;
        let screen = egui::vec2(200.0, 200.0);
        let setup = || {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Rect {
                x: (2.0, 8.0),
                y: (2.0, 8.0),
            }));
            plot.rois[0].editable = true;
            let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            (ctx, plot, resp.transform)
        };
        let drag = |ctx: &egui::Context, plot: &mut Plot, from: Pos2| {
            let _ = run_mode_frame(ctx, plot, mode, press_at(screen, from));
            let _ = run_mode_frame(
                ctx,
                plot,
                mode,
                move_to(screen, from + egui::vec2(6.0, 0.0)),
            );
            let _ = run_mode_frame(
                ctx,
                plot,
                mode,
                move_to(screen, from + egui::vec2(12.0, 0.0)),
            );
            run_mode_frame(
                ctx,
                plot,
                mode,
                release_at(screen, from + egui::vec2(12.0, 0.0)),
            )
            .0
        };

        let (ctx, mut plot, t) = setup();
        let limits = plot.limits;
        let on_edge = t.data_to_pixel(2.0, 5.0);
        let _ = drag(&ctx, &mut plot, on_edge);
        assert_eq!(plot.limits, limits, "an edge grab must not pan");
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, .. } => {
                assert_ne!(x.0, 2.0, "the grabbed left edge moved")
            }
            other => panic!("{other:?}"),
        }

        let (ctx, mut plot, t) = setup();
        let limits = plot.limits;
        let outside = t.data_to_pixel(9.5, 9.5);
        let _ = drag(&ctx, &mut plot, outside);
        assert_ne!(plot.limits, limits, "a drag off the ROI still pans");
    }

    /// A 200x200 pan-mode plot holding one range over data [2, 8] of
    /// [0, 10], spanning X (`vertical == false` for the Y band).
    struct RangeRig {
        ctx: egui::Context,
        plot: Plot,
        t: crate::core::transform::Transform,
        spans_x: bool,
    }

    impl RangeRig {
        fn new(spans_x: bool, range: (f64, f64), editable: bool) -> Self {
            use crate::core::roi::Roi;
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.add_roi(ManagedRoi::new(if spans_x {
                Roi::VRange { x: range }
            } else {
                Roi::HRange { y: range }
            }));
            plot.rois[0].editable = editable;
            let screen = egui::vec2(200.0, 200.0);
            let mode = PlotInteractionMode::Pan;
            let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
            Self {
                ctx,
                plot,
                t: resp.transform,
                spans_x,
            }
        }

        /// The pixel `off` px along the range axis from data `v`, away from
        /// the middle of the other axis.
        fn at(&self, v: f64, off: f32) -> Pos2 {
            if self.spans_x {
                self.t.data_to_pixel(v, 3.0) + egui::vec2(off, 0.0)
            } else {
                self.t.data_to_pixel(3.0, v) + egui::vec2(0.0, off)
            }
        }

        fn cursor(&mut self, raw: egui::RawInput) -> egui::CursorIcon {
            let Self { ctx, plot, .. } = self;
            ctx.run_headless(raw, |ui| {
                let _ = PlotView::new().show_with_interaction(ui, plot, PlotInteractionMode::Pan);
            })
            .platform_output
            .cursor_icon
        }

        fn hover(&mut self, p: Pos2) -> egui::CursorIcon {
            self.cursor(move_to(egui::vec2(200.0, 200.0), p))
        }

        /// Drag from `from` to `to`, returning the cursor of the last drag
        /// frame.
        fn drag(&mut self, from: Pos2, to: Pos2) -> egui::CursorIcon {
            let screen = egui::vec2(200.0, 200.0);
            let _ = self.cursor(press_at(screen, from));
            let _ = self.cursor(move_to(screen, from.lerp(to, 0.5)));
            let during = self.cursor(move_to(screen, to));
            let _ = self.cursor(release_at(screen, to));
            during
        }

        fn range(&self) -> (f64, f64) {
            match self.plot.rois[0].roi {
                Roi::VRange { x } => x,
                crate::core::roi::Roi::HRange { y } => y,
                ref other => panic!("{other:?}"),
            }
        }

        fn size_cursor(&self) -> egui::CursorIcon {
            if self.spans_x {
                egui::CursorIcon::ResizeHorizontal
            } else {
                egui::CursorIcon::ResizeVertical
            }
        }
    }

    #[track_caller]
    fn assert_range(got: (f64, f64), want: (f64, f64)) {
        assert!(
            (got.0 - want.0).abs() < 1e-3 && (got.1 - want.1).abs() < 1e-3,
            "range {got:?}, want {want:?}"
        );
    }

    /// silx picks a range limit within `_PICK_OFFSET` = 3 px of its line.
    fn range_limit_is_picked_within_three_px(limit: f64, to: f64, want: (f64, f64)) {
        for spans_x in [true, false] {
            for side in [-1.0, 1.0] {
                let mut rig = RangeRig::new(spans_x, (2.0, 8.0), true);
                let near = rig.at(limit, side * 2.9);
                assert_eq!(rig.hover(near), rig.size_cursor());
                let during = rig.drag(near, rig.at(to, 0.0));
                assert_range(rig.range(), want);
                assert_eq!(during, rig.size_cursor(), "cursor kept while dragging");

                let mut rig = RangeRig::new(spans_x, (2.0, 8.0), true);
                let limits = rig.plot.limits;
                let far = rig.at(limit, side * 4.0);
                assert_eq!(rig.hover(far), egui::CursorIcon::Default);
                let _ = rig.drag(far, rig.at(to, 0.0));
                assert_range(rig.range(), (2.0, 8.0));
                assert_ne!(rig.plot.limits, limits, "4 px off the line pans");
            }
        }
    }

    #[test]
    fn range_min_line_is_picked_within_three_px() {
        range_limit_is_picked_within_three_px(2.0, 3.0, (3.0, 8.0));
    }

    #[test]
    fn range_max_line_is_picked_within_three_px() {
        range_limit_is_picked_within_three_px(8.0, 7.0, (2.0, 7.0));
    }

    #[test]
    fn range_centre_line_drag_moves_the_range() {
        // silx `_cenPositionChanged`: `setCenter(marker position)`.
        for spans_x in [true, false] {
            let mut rig = RangeRig::new(spans_x, (2.0, 8.0), true);
            let limits = rig.plot.limits;
            let grab = rig.at(5.0, 2.9);
            assert_eq!(rig.hover(grab), rig.size_cursor());
            let during = rig.drag(grab, rig.at(6.0, 0.0));
            assert_range(rig.range(), (3.0, 9.0));
            assert_eq!(rig.plot.limits, limits);
            assert_eq!(during, rig.size_cursor());
        }
    }

    #[test]
    fn three_point_arc_drag_ends_with_normalized_thickness() {
        use crate::core::roi::Roi;
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        // Thicker than its radius: half the weight 6 against radius 2.
        plot.add_roi(ManagedRoi::new(Roi::Arc(ArcGeometry::Circle {
            center: (5.0, 5.0),
            radius: 2.0,
            weight: 6.0,
            start_angle: 0.0,
            end_angle: std::f64::consts::PI,
        })));
        plot.rois[0].editable = true;
        let screen = egui::vec2(200.0, 200.0);
        let input = screen_input(screen);
        let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, input.clone());
        let (resp, _) = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, input);
        let from = resp.transform.data_to_pixel(5.0, 7.0);
        let to = resp.transform.data_to_pixel(5.0, 7.5);
        for raw in [
            press_at(screen, from),
            move_to(screen, from.lerp(to, 0.5)),
            move_to(screen, to),
            release_at(screen, to),
        ] {
            let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, raw);
        }
        let Roi::Arc(ArcGeometry::Circle { radius, weight, .. }) = plot.rois[0].roi else {
            panic!("not an arc");
        };
        // silx `_normalizeGeometry`: the inner radius becomes 0.
        assert!((weight - 2.0 * radius).abs() < 1e-9, "{radius} {weight}");
        assert!(radius > 2.2, "{radius}");
    }

    #[test]
    fn shift_drag_snaps_a_band_end_to_45_degrees() {
        use crate::core::roi::Roi;
        // Dragged end, the other one, and where the drag goes.
        for (grab, other, to) in [
            ((6.0, 5.0), (3.0, 5.0), (6.0, 6.0)),
            ((3.0, 5.0), (6.0, 5.0), (3.0, 6.0)),
        ] {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            plot.add_roi(ManagedRoi::new(Roi::Band {
                begin: (3.0, 5.0),
                end: (6.0, 5.0),
                width: 0.5,
            }));
            plot.rois[0].editable = true;
            let screen = egui::vec2(200.0, 200.0);
            let input = screen_input(screen);
            let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, input.clone());
            let (resp, _) = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, input);
            let from = resp.transform.data_to_pixel(grab.0, grab.1);
            let at = resp.transform.data_to_pixel(to.0, to.1);
            let mut shift = screen_input(screen);
            shift
                .events
                .push(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
            for raw in [
                press_at(screen, from),
                shift,
                move_to(screen, from.lerp(at, 0.5)),
                move_to(screen, at),
                release_at(screen, at),
            ] {
                let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, raw);
            }
            let Roi::Band { begin, end, .. } = plot.rois[0].roi else {
                panic!("not a band");
            };
            let moved = if grab.0 > other.0 { end } else { begin };
            // 18 degrees off the axis snaps to it, keeping the length.
            let length = f64::hypot(to.0 - other.0, to.1 - other.1);
            let x = other.0 + length.copysign(to.0 - other.0 + grab.0 - other.0);
            assert!((moved.1 - 5.0).abs() < 1e-4, "{grab:?}: {moved:?}");
            assert!((moved.0 - x).abs() < 1e-4, "{grab:?}: {moved:?} {x}");
        }
    }

    /// A press, a move and a release from `from` to `to` over a 0..10 plot;
    /// the responses of the three frames.
    fn gesture(plot: &mut Plot, from: (f64, f64), to: (f64, f64)) -> Vec<PlotResponse> {
        let ctx = egui::Context::default();
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let input = screen_input(screen);
        let _ = run_mode_frame(&ctx, plot, PlotInteractionMode::Zoom, input.clone());
        let (resp, _) = run_mode_frame(&ctx, plot, PlotInteractionMode::Zoom, input);
        let from = resp.transform.data_to_pixel(from.0, from.1);
        let to = resp.transform.data_to_pixel(to.0, to.1);
        [
            press_at(screen, from),
            move_to(screen, to),
            release_at(screen, to),
        ]
        .into_iter()
        .map(|raw| run_mode_frame(&ctx, plot, PlotInteractionMode::Zoom, raw).0)
        .collect()
    }

    /// The cursor shown half way through (`during` frames in) a primary drag
    /// from `from` to `to` over a 0..10 plot.
    fn drag_cursor(plot: &mut Plot, from: (f64, f64), to: (f64, f64)) -> egui::CursorIcon {
        let ctx = egui::Context::default();
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        let screen = egui::vec2(200.0, 200.0);
        let mut cursor = |raw| {
            let mut t = None;
            let out = ctx.run_headless(raw, |ui| {
                let r = PlotView::new().show_with_interaction(ui, plot, PlotInteractionMode::Zoom);
                t = Some(r.transform);
            });
            (t.unwrap(), out.platform_output.cursor_icon)
        };
        let _ = cursor(screen_input(screen));
        let (t, _) = cursor(screen_input(screen));
        let from = t.data_to_pixel(from.0, from.1);
        let to = t.data_to_pixel(to.0, to.1);
        let _ = cursor(press_at(screen, from));
        cursor(move_to(screen, to)).1
    }

    #[test]
    fn a_zoom_drag_over_a_marker_keeps_the_arrow_cursor() {
        use crate::core::marker::Marker;
        // silx sets the marker cursor from `Idle.onMove` only.
        for marker in [
            Marker::point(7.0, 7.0).with_draggable(true),
            Marker::point(7.0, 7.0).with_selectable(true),
        ] {
            let mut plot = Plot::new(0);
            plot.add_marker(marker);
            plot.marker_handles.push(7);
            let during = drag_cursor(&mut plot, (2.0, 2.0), (7.0, 7.0));
            assert_eq!(during, egui::CursorIcon::Default);
        }
    }

    #[test]
    fn an_roi_drag_keeps_its_handle_cursor() {
        let mut plot = Plot::new(0);
        plot.add_roi(ManagedRoi::new(Roi::Rect {
            x: (2.0, 6.0),
            y: (2.0, 6.0),
        }));
        plot.rois[0].editable = true;
        // The centre handle, then a corner.
        let during = drag_cursor(&mut plot, (4.0, 4.0), (5.0, 5.0));
        assert_eq!(during, egui::CursorIcon::Move);
        let during = drag_cursor(&mut plot, (7.0, 7.0), (8.0, 8.0));
        assert_eq!(during, egui::CursorIcon::ResizeNeSw);
    }

    #[test]
    fn an_roi_handle_above_a_marker_takes_the_drag() {
        use crate::core::marker::Marker;
        // silx handles are markers: `_pickTopMost` takes the one on top.
        let mut plot = Plot::new(0);
        plot.add_marker(Marker::vline(5.0).with_draggable(true));
        plot.marker_handles.push(7);
        plot.add_roi(ManagedRoi::new(Roi::VRange { x: (5.0, 8.0) }));
        plot.rois[0].editable = true;
        let frames = gesture(&mut plot, (5.0, 5.0), (3.0, 5.0));
        assert!(frames.iter().all(|r| r.marker_drag_started.is_none()));
        let Roi::VRange { x } = plot.rois[0].roi else {
            panic!("not a range");
        };
        assert!((x.0 - 3.0).abs() < 1e-4, "{x:?}");
    }

    #[test]
    fn an_roi_handle_under_another_roi_body_takes_the_drag() {
        // silx cannot pick a shape, so a body never hides a handle.
        let mut plot = Plot::new(0);
        plot.add_roi(ManagedRoi::new(Roi::Point { x: 5.0, y: 5.0 }));
        plot.add_roi(ManagedRoi::new(Roi::Rect {
            x: (2.0, 9.0),
            y: (2.0, 9.0),
        }));
        plot.rois[0].editable = true;
        plot.rois[1].editable = true;
        let _ = gesture(&mut plot, (5.0, 5.0), (3.0, 4.0));
        let Roi::Point { x, y } = plot.rois[0].roi else {
            panic!("not a point");
        };
        assert!((x - 3.0).abs() < 1e-4 && (y - 4.0).abs() < 1e-4, "{x} {y}");
    }

    #[test]
    fn a_click_on_a_marker_above_an_roi_leaves_it_alone() {
        use crate::core::marker::Marker;
        // silx `_plotSignals` resolves a click with `_getMarkerAt`.
        let mut plot = Plot::new(0);
        plot.add_roi(ManagedRoi::new(Roi::Rect {
            x: (2.0, 8.0),
            y: (2.0, 8.0),
        }));
        plot.rois[0].selectable = true;
        plot.add_marker(Marker::point(5.0, 5.0));
        plot.marker_handles.push(7);
        let frames = gesture(&mut plot, (5.0, 5.0), (5.0, 5.0));
        assert!(frames.iter().all(|r| r.roi_make_current.is_none()));
        let frames = gesture(&mut plot, (3.0, 3.0), (3.0, 3.0));
        assert!(frames.iter().any(|r| r.roi_make_current == Some(0)));
    }

    #[test]
    fn a_right_axis_marker_is_grabbed_where_it_is_drawn() {
        // silx `pickItem` maps a marker through its own Y axis.
        use crate::core::marker::Marker;
        let mut plot = Plot::new(0);
        plot.y2 = (0.0, 100.0);
        plot.add_marker(
            Marker::point(5.0, 70.0)
                .with_y_axis(crate::YAxis::Right)
                .with_draggable(true),
        );
        plot.marker_handles.push(7);
        let frames = gesture(&mut plot, (5.0, 7.0), (6.0, 7.0));
        assert!(frames.iter().any(|r| r.marker_drag_started == Some(7)));
    }

    #[test]
    fn range_body_is_not_a_grab_target() {
        // A silx range ROI is three line markers; there is no area to drag.
        for spans_x in [true, false] {
            let mut rig = RangeRig::new(spans_x, (2.0, 8.0), true);
            rig.plot.rois[0].selectable = true;
            let limits = rig.plot.limits;
            let body = rig.at(3.5, 0.0);
            assert_eq!(rig.hover(body), egui::CursorIcon::Default);
            let _ = rig.drag(body, rig.at(4.5, 0.0));
            assert_range(rig.range(), (2.0, 8.0));
            assert_ne!(rig.plot.limits, limits, "a drag inside the range pans");
            assert_eq!(
                interaction::roi_grab_at(&rig.plot.rois, &rig.t, body, |_| true),
                None,
                "nor is the body clickable"
            );
        }
    }

    #[test]
    fn coincident_range_lines_pick_the_max_limit() {
        // silx adds centre, min, max and picks front to back.
        for spans_x in [true, false] {
            let mut rig = RangeRig::new(spans_x, (5.0, 5.0), true);
            let grab = rig.at(5.0, 0.0);
            let _ = rig.drag(grab, rig.at(7.0, 0.0));
            assert_range(rig.range(), (5.0, 7.0));
        }
    }

    #[test]
    fn non_editable_range_line_shows_pointing_only_when_selectable() {
        // silx `_setCursorForMarker`: draggable, else selectable, else none.
        for spans_x in [true, false] {
            for v in [2.0, 5.0, 8.0] {
                let mut rig = RangeRig::new(spans_x, (2.0, 8.0), false);
                let p = rig.at(v, 0.0);
                assert_eq!(rig.hover(p), egui::CursorIcon::Default);
                rig.plot.rois[0].selectable = true;
                assert_eq!(rig.hover(p), egui::CursorIcon::PointingHand);
                rig.plot.rois[0].visible = false;
                assert_eq!(rig.hover(p), egui::CursorIcon::Default);
            }
        }
    }

    #[test]
    fn locked_roi_on_top_does_not_block_the_editable_one_below() {
        // silx `ItemsInteraction.beginDrag`: `_pickTopMost(x, y, isDraggable)`.
        for spans_x in [true, false] {
            let mut rig = RangeRig::new(spans_x, (2.0, 8.0), true);
            let mut locked = ManagedRoi::new(rig.plot.rois[0].roi.clone());
            locked.editable = false;
            rig.plot.add_roi(locked);
            rig.plot.rois[1].selectable = true;
            let grab = rig.at(2.0, 0.0);
            assert_eq!(rig.hover(grab), rig.size_cursor());
            let _ = rig.drag(grab, rig.at(3.0, 0.0));
            assert_range(rig.range(), (3.0, 8.0));
        }

        use crate::core::roi::Roi;
        let (ctx, mut plot, t) = {
            let ctx = egui::Context::default();
            let mut plot = Plot::new(0);
            plot.limits = (0.0, 10.0, 0.0, 10.0);
            let rect = Roi::Rect {
                x: (2.0, 8.0),
                y: (2.0, 8.0),
            };
            let mut below = ManagedRoi::new(rect.clone());
            below.editable = true;
            below.selectable = true;
            plot.add_roi(below);
            let mut locked = ManagedRoi::new(rect);
            locked.editable = false;
            plot.add_roi(locked);
            let screen = screen_input(egui::vec2(200.0, 200.0));
            let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, screen.clone());
            let (resp, _) = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, screen);
            (ctx, plot, resp.transform)
        };
        let body = t.data_to_pixel(5.0, 5.0);
        // silx `_plotSignals` takes `_getMarkerAt`: draggable, else selectable.
        let resp = click_frames(&ctx, &mut plot, PlotInteractionMode::Pan, body);
        assert_eq!(resp.roi_make_current, Some(0));
        let screen = egui::vec2(200.0, 200.0);
        let to = t.data_to_pixel(6.0, 6.0);
        for raw in [
            press_at(screen, body),
            move_to(screen, body.lerp(to, 0.5)),
            move_to(screen, to),
            release_at(screen, to),
        ] {
            let _ = run_mode_frame(&ctx, &mut plot, PlotInteractionMode::Pan, raw);
        }
        assert_ne!(plot.rois[0].roi, plot.rois[1].roi, "the lower ROI moved");
        assert_eq!(
            plot.rois[1].roi,
            Roi::Rect {
                x: (2.0, 8.0),
                y: (2.0, 8.0),
            }
        );
    }

    #[test]
    fn markers_and_roi_handles_are_picked_within_three_px_along_each_axis() {
        // silx `BackendOpenGL.pickItem` with `_PICK_OFFSET` = 3.
        use crate::core::roi::Roi;
        let screen = egui::vec2(200.0, 200.0);
        let point = Roi::Point { x: 5.0, y: 5.0 };
        let vline = Roi::VLine { x: 5.0 };
        for (off, picked) in [(egui::vec2(2.9, 2.9), true), (egui::vec2(4.0, 0.0), false)] {
            for item in [Some(point.clone()), Some(vline.clone()), None] {
                let ctx = egui::Context::default();
                let mut plot = Plot::new(0);
                plot.limits = (0.0, 10.0, 0.0, 10.0);
                match &item {
                    Some(roi) => {
                        let mut managed = ManagedRoi::new(roi.clone());
                        managed.editable = true;
                        plot.add_roi(managed);
                    }
                    None => {
                        let marker = crate::core::marker::Marker::point(5.0, 5.0);
                        plot.add_marker(marker.with_draggable(true));
                        plot.marker_handles.push(42);
                    }
                }
                let mode = PlotInteractionMode::Pan;
                let _ = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
                let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
                let from = resp.transform.data_to_pixel(5.0, 5.0) + off;
                let to = from + egui::vec2(20.0, 0.0);
                let limits = plot.limits;
                for raw in [
                    press_at(screen, from),
                    move_to(screen, from.lerp(to, 0.5)),
                    move_to(screen, to),
                    release_at(screen, to),
                ] {
                    let _ = run_mode_frame(&ctx, &mut plot, mode, raw);
                }
                assert_eq!(plot.limits == limits, picked, "{item:?} {off:?}");
            }
        }
    }

    #[test]
    fn roi_drag_cancelled_on_mid_drag_mode_switch() {
        // A body-translate ROI drag started in a grab-allowing mode (Select)
        // must NOT keep editing the ROI if the mode switches mid-drag to one
        // that does not grab ROI edges (MaskDraw), and must not resume when the
        // mode switches back — the stale drag is cancelled (silx
        // `setInteractiveMode` resets the in-progress interaction).
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (1.0, 9.0),
            y: (1.0, 9.0),
        }));
        let screen = egui::vec2(200.0, 200.0);

        let (_r0, area) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            screen_input(screen),
        );
        let c = area.center();
        let a_px = c + egui::vec2(8.0, 8.0);
        let b_px = c + egui::vec2(18.0, -2.0);

        // Start the drag in Select and anchor the grab (drag_started fires by
        // the first move at the latest).
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            press_at(screen, c),
        );
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            move_to(screen, a_px),
        );
        let before = match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => (*x, *y),
            other => panic!("{other:?}"),
        };

        // Mid-drag switch to MaskDraw (no ROI-edge grab) and move: the drag is
        // cancelled, so no edit lands this frame.
        let (resp, _) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::MaskDraw,
            move_to(screen, b_px),
        );
        assert_eq!(
            resp.roi_changed, None,
            "ROI must not edit in a mode that does not grab ROI edges"
        );
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => {
                assert_eq!((*x, *y), before, "rect unchanged after the mode switch")
            }
            other => panic!("{other:?}"),
        }

        // Switching back to Select must not resume the cancelled drag; with the
        // button still held (no new drag_started), a further move does nothing.
        let (resp2, _) = run_mode_frame(
            &ctx,
            &mut plot,
            PlotInteractionMode::Select,
            move_to(screen, c),
        );
        assert_eq!(
            resp2.roi_changed, None,
            "cancelled drag must not resume when the mode switches back"
        );
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => {
                assert_eq!(
                    (*x, *y),
                    before,
                    "rect still unchanged after switching back"
                )
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn circle_perimeter_drag_resizes_end_to_end_under_inverted_y() {
        // End-to-end (apply_interaction) proof that the circle's perimeter handle
        // is grabbable and resizes the radius — even on an inverted-Y image plot.
        // This distinguishes the real edge-grab path from the body-translate
        // fallback (the user reported circle/ellipse "only translate").
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y_inverted = true;
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Circle {
            center: (5.0, 5.0),
            radius: 3.0,
        }));
        plot.rois[0].editable = true;
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);

        let (r0, _area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let t = r0.transform;
        // Perimeter handle at data (center.x + r, center.y) = (8, 5).
        let handle_px = t.data_to_pixel(8.0, 5.0);

        // Press on the handle, anchor the grab with a small move that stays
        // within the handle's grab radius, then drag out to data (9,5): the
        // radius must grow from 3 to 4 (perimeter resize, not a translate).
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, handle_px));
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, handle_px + egui::vec2(2.0, 0.0)),
        );
        let target_px = t.data_to_pixel(9.0, 5.0);
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, target_px));
        assert_eq!(resp.roi_changed, Some(0), "perimeter grab edits the ROI");
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Circle { center, radius } => {
                assert!(
                    (center.0 - 5.0).abs() < 1e-6 && (center.1 - 5.0).abs() < 1e-6,
                    "center unchanged: {center:?}"
                );
                assert!(
                    (*radius - 4.0).abs() < 1e-6,
                    "radius grew to 4, got {radius}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn rect_corner_drag_resizes_diagonally_end_to_end_under_inverted_y() {
        // End-to-end (apply_interaction) proof that a rect CORNER handle is
        // grabbable and resizes diagonally. The user reported "직사각형 ...
        // 상하/좌우로는 되는데 대각선은 안됨" — rect side (top/bottom/left/right)
        // resize worked but the diagonal corner did not. A corner is a point
        // handle, un-grabbable before the press-origin anchor (the cursor
        // drifts off the 6px corner zone before egui recognizes the drag); the
        // side handles always worked because their grab zone is a line.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y_inverted = true;
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Rect {
            x: (2.0, 7.0),
            y: (2.0, 7.0),
        }));
        plot.rois[0].editable = true;
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);

        let (r0, _area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let t = r0.transform;
        // Data corner (x.max, y.max) = (7, 7).
        let corner_px = t.data_to_pixel(7.0, 7.0);

        // Press on the corner, anchor with a small within-grab move, then drag
        // the corner out to data (9, 9): the (x.max, y.max) corner follows while
        // the opposite (x.min, y.min) corner stays fixed.
        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, corner_px));
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, corner_px + egui::vec2(2.0, 2.0)),
        );
        let target_px = t.data_to_pixel(9.0, 9.0);
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, target_px));
        assert_eq!(resp.roi_changed, Some(0), "corner grab edits the ROI");
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Rect { x, y } => {
                assert!((x.0 - 2.0).abs() < 1e-6, "x.min fixed: {x:?}");
                assert!((y.0 - 2.0).abs() < 1e-6, "y.min fixed: {y:?}");
                assert!((x.1 - 9.0).abs() < 1e-6, "x.max followed cursor: {x:?}");
                assert!((y.1 - 9.0).abs() < 1e-6, "y.max followed cursor: {y:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ellipse_axis_handle_drag_resizes_end_to_end_under_inverted_y() {
        // End-to-end (apply_interaction) proof that an ellipse axis handle is
        // grabbable and resizes a semi-axis. The user reported "타원은 위치 이동만
        // 가능하고 크기조절이 안됨" — ellipse only translated, no resize. The axis
        // handle is a point handle, un-grabbable before the press-origin anchor.
        let ctx = egui::Context::default();
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 10.0, 0.0, 10.0);
        plot.y_inverted = true;
        plot.add_roi(ManagedRoi::new(crate::core::roi::Roi::Ellipse {
            center: (5.0, 5.0),
            radii: (3.0, 2.0),
            orientation: 0.0,
        }));
        plot.rois[0].editable = true;
        let mode = PlotInteractionMode::Select;
        let screen = egui::vec2(200.0, 200.0);

        let (r0, _area) = run_mode_frame(&ctx, &mut plot, mode, screen_input(screen));
        let t = r0.transform;
        // x-axis handle at data (center.x + radii.0, center.y) = (8, 5).
        let handle_px = t.data_to_pixel(8.0, 5.0);

        let _ = run_mode_frame(&ctx, &mut plot, mode, press_at(screen, handle_px));
        let _ = run_mode_frame(
            &ctx,
            &mut plot,
            mode,
            move_to(screen, handle_px + egui::vec2(2.0, 0.0)),
        );
        // Drag out to data (9, 5): the x semi-axis grows 3 -> 4, the y one and
        // the center stay put.
        let target_px = t.data_to_pixel(9.0, 5.0);
        let (resp, _) = run_mode_frame(&ctx, &mut plot, mode, move_to(screen, target_px));
        assert_eq!(resp.roi_changed, Some(0), "axis-handle grab edits the ROI");
        match &plot.rois[0].roi {
            crate::core::roi::Roi::Ellipse {
                center,
                radii,
                orientation,
            } => {
                assert!(
                    (center.0 - 5.0).abs() < 1e-6 && (center.1 - 5.0).abs() < 1e-6,
                    "center unchanged: {center:?}"
                );
                assert!(
                    (radii.0 - 4.0).abs() < 1e-6,
                    "axis0 semi-axis grew to 4: {radii:?}"
                );
                assert!(
                    (radii.1 - 2.0).abs() < 1e-6,
                    "axis1 semi-axis unchanged: {radii:?}"
                );
                // A purely horizontal drag keeps the ellipse axis-aligned.
                assert!(
                    orientation.abs() < 1e-6,
                    "orientation stays 0 for an on-axis drag: {orientation}"
                );
            }
            other => panic!("{other:?}"),
        }
    }
}
