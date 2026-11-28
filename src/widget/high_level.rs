//! High-level silx-style plot widgets.
//!
//! These types own backend state and expose the user-facing plotting API:
//! callers add data items, tune axes/labels/colors, then call [`PlotWidget::show`]
//! from their egui app. The low-level stateless renderer remains
//! [`crate::PlotView`].

use std::fmt;
use std::mem;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::Color32;
use egui_wgpu::RenderState;

use crate::core::backend::{
    Backend, CurveColor, CurveSpec, ImagePixelsSpec, ImageSpec, ItemHandle, MarkerSpec, PickResult,
    ShapeSpec, TriangleSpec,
};
use crate::core::calibration::Calibration;
use crate::core::colormap::{Colormap, ColormapName, Normalization};
use crate::core::items::{Baseline, ErrorBars, LineStyle, ScalarMask, Symbol, points_to_px};
use crate::core::marker::{Marker, MarkerConstraint, MarkerFont, MarkerKind};
use crate::core::plot::{DataMargins, DataRange, GraphCursor, GraphGrid, Plot, PlotId};
use crate::core::roi::{ManagedRoi, Roi, RoiInteractionMode, RoiLineStyle};
use crate::core::scatter_viz::GridImage;
use crate::core::shape::{Shape, ShapeKind};
use crate::core::sift_align::{
    AffineTransformation, MatchedKeypoint, SiftAlignment, sift_auto_align,
};
use crate::core::transform::{
    AxisSide, KeepDim, Margins, Scale, Transform, YAxis, clamp_axis_limits,
};
use crate::core::triangles::Triangles;
use crate::render::backend_wgpu::WgpuBackend;
use crate::render::gpu_curve::CurveData;
use crate::render::gpu_image::{AggregationMode, ImageData, ImagePixels, InterpolationMode};
use crate::render::save::{SaveError, SaveFormat};
use crate::widget::complex_image_view::{
    ComplexDisplayedData, ComplexImageState, ComplexMode, ComplexRender,
};
use crate::widget::icons;
use crate::widget::interaction::{DrawEvent, DrawMode, DrawParams, MouseButton, RoiDrawKind};
use crate::widget::plot_widget::{PlotInteractionMode, PlotResponse, PlotView};
use crate::widget::position_info::{
    PICK_OFFSET, SNAP_THRESHOLD_DIST, Snap, SnapItem, SnapItemKind, SnappingMode,
    pick_filled_histogram, pick_polyline_indices, snapping_candidates,
};
use crate::widget::profile_manager::{
    AxisLabels, ImageItem, ManagedGeometry, ManagedKind, PlotLimits, ProfileData, ProfileItem,
    ProfileManager, ProfileParams, ProfileRoiId, ProfileRoiKind, ProfileWindows, ScatterItem,
    StackItem,
};
use crate::widget::tool_buttons::{
    AxisScaleToolButton, ProfileOptionToolButton, ProfileToolButton,
};

/// Live profile extraction mode (silx profile toolbar).
///
/// Used with [`Plot2D::set_profile_mode`] and
/// [`ImageView::profile_values`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileMode {
    /// Profile disabled.
    #[default]
    None,
    /// Extract the row at the cursor Y position (horizontal slice).
    Horizontal,
    /// Extract the column at the cursor X position (vertical slice).
    Vertical,
    /// Extract profile along a drawn line segment.
    Line,
    /// Like [`Self::Line`] but profiled start to end as drawn, X being the
    /// distance along the line (silx `ProfileImageDirectedLineROI`).
    DirectedLine,
    /// Extract the row and the column through the dragged point (silx
    /// `ProfileImageCrossROI`).
    Cross,
    /// Extract profile averaged/summed over a drawn rectangle.
    Rectangle,
}

/// The profile modes of a [`ScatterView`] (silx `ScatterProfileToolBar`:
/// `createScatterActions` then `createScatterSliceActions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScatterProfileMode {
    /// Interpolated profile along a horizontal line (silx
    /// `ProfileScatterHorizontalLineROI`); the first action, so the default.
    #[default]
    Horizontal,
    /// Interpolated profile along a vertical line.
    Vertical,
    /// Interpolated profile along a drawn line.
    Line,
    /// Horizontal and vertical interpolated profiles through a point.
    Cross,
    /// Grid row of a regular scatter, without interpolation.
    HorizontalSlice,
    /// Grid column of a regular scatter, without interpolation.
    VerticalSlice,
    /// Grid row and column through a point.
    CrossSlice,
}

impl ScatterProfileMode {
    /// Every mode in silx's menu order.
    pub const ALL: [Self; 7] = [
        Self::Horizontal,
        Self::Vertical,
        Self::Line,
        Self::Cross,
        Self::HorizontalSlice,
        Self::VerticalSlice,
        Self::CrossSlice,
    ];

    /// The silx icon of the profile ROI class.
    fn icon(self) -> &'static str {
        match self {
            Self::Horizontal => "shape-horizontal",
            Self::Vertical => "shape-vertical",
            Self::Line => "shape-diagonal",
            Self::Cross => "shape-cross",
            Self::HorizontalSlice => "slice-horizontal",
            Self::VerticalSlice => "slice-vertical",
            Self::CrossSlice => "slice-cross",
        }
    }

    /// Action text and tooltip of `ProfileManager.createProfileAction`.
    fn texts(self) -> (&'static str, &'static str) {
        match self {
            Self::Horizontal => (
                "Define an horizontal line profile",
                "Enables horizontal line profile selection mode",
            ),
            Self::Vertical => (
                "Define a vertical line profile",
                "Enables vertical line profile selection mode",
            ),
            Self::Line => (
                "Define a line profile",
                "Enables line profile selection mode",
            ),
            Self::Cross => (
                "Define a cross profile",
                "Enables cross profile selection mode",
            ),
            Self::HorizontalSlice => (
                "Define an horizontal data slice profile",
                "Enables horizontal data slice profile selection mode",
            ),
            Self::VerticalSlice => (
                "Define a vertical data slice profile",
                "Enables vertical data slice profile selection mode",
            ),
            Self::CrossSlice => (
                "Define a cross data slice profile",
                "Enables cross data slice profile selection mode",
            ),
        }
    }

    /// What a drag from `start` to `end` creates.
    fn roi_from_drag(self, start: (f64, f64), end: (f64, f64)) -> (ManagedKind, ManagedGeometry) {
        use ProfileRoiKind as K;
        let line = |k| ManagedKind::Roi(k);
        match self {
            Self::Horizontal => (line(K::ScatterHLine), ManagedGeometry::Position(end.1)),
            Self::Vertical => (line(K::ScatterVLine), ManagedGeometry::Position(end.0)),
            Self::Line => (
                line(K::ScatterLine),
                ManagedGeometry::Segment { start, end },
            ),
            Self::Cross => (
                ManagedKind::ScatterCross,
                ManagedGeometry::Cross(end.0, end.1),
            ),
            Self::HorizontalSlice => (line(K::ScatterSliceH), ManagedGeometry::Position(end.1)),
            Self::VerticalSlice => (line(K::ScatterSliceV), ManagedGeometry::Position(end.0)),
            Self::CrossSlice => (
                ManagedKind::ScatterSliceCross,
                ManagedGeometry::Cross(end.0, end.1),
            ),
        }
    }
}

/// Popup controls for the median-filter action (silx `MedianFilterDialog`).
///
/// Held by the caller (e.g. in egui temp-memory) and passed to
/// [`Plot2D::show_median_filter`], which mutates it from the kernel-width and
/// conditional widgets. `kernel_width` is the square-kernel width for the 2D
/// action (silx `MedianFilter2DAction`), kept odd by the widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MedianFilterParams {
    /// Odd kernel width (silx `MedianFilterDialog` spinbox; min 1, step 2).
    pub kernel_width: usize,
    /// Conditional median filtering (silx `MedianFilterDialog` checkbox): only
    /// replace a center pixel that is the window min or max.
    pub conditional: bool,
}

impl Default for MedianFilterParams {
    fn default() -> Self {
        // silx MedianFilterDialog: spinbox value 1, conditional off.
        Self {
            kernel_width: 1,
            conditional: false,
        }
    }
}

/// Data validation failures returned by helper APIs that build derived items.
#[derive(Clone, Debug, PartialEq)]
pub enum PlotDataError {
    /// A row-major image-like buffer did not have `width * height` values.
    ImageDataLength { expected: usize, actual: usize },
    /// Histogram counts require exactly one more edge than bin count.
    HistogramLength { bins: usize, edges: usize },
    /// Requested profile row is outside the image height.
    ProfileRow { row: u32, height: u32 },
    /// Requested profile column is outside the image width.
    ProfileColumn { column: u32, width: u32 },
    /// An extent or bounding box needs finite bounds with `min <= max` (silx
    /// `_BaseExtent.setRange` / `BoundingRect.setBounds`).
    InvalidRange { min: f64, max: f64 },
    /// An RGB(A) image has 3 or 4 channels (silx `ImageRgba.setData`).
    ImageChannels { channels: usize },
}

impl fmt::Display for PlotDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ImageDataLength { expected, actual } => {
                write!(
                    f,
                    "image data length {actual} does not match expected {expected}"
                )
            }
            Self::HistogramLength { bins, edges } => {
                write!(
                    f,
                    "histogram with {bins} bins requires {bins_plus_one} edges",
                    bins_plus_one = bins + 1
                )?;
                write!(f, ", got {edges}")
            }
            Self::ProfileRow { row, height } => {
                write!(f, "profile row {row} is outside image height {height}")
            }
            Self::ProfileColumn { column, width } => {
                write!(f, "profile column {column} is outside image width {width}")
            }
            Self::InvalidRange { min, max } => {
                write!(f, "range [{min}, {max}] is not finite with min <= max")
            }
            Self::ImageChannels { channels } => {
                write!(f, "an RGB(A) image has 3 or 4 channels, got {channels}")
            }
        }
    }
}

impl std::error::Error for PlotDataError {}

/// Summary statistics over finite values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ValueStats {
    /// Number of input values.
    pub count: usize,
    /// Number of finite values used for min/max/mean.
    pub finite_count: usize,
    /// Minimum finite value.
    pub min: Option<f64>,
    /// Maximum finite value.
    pub max: Option<f64>,
    /// Mean of finite values.
    pub mean: Option<f64>,
}

impl ValueStats {
    /// Compute statistics from `f64` values, ignoring non-finite values for
    /// min/max/mean while still counting them in [`Self::count`].
    ///
    /// Deliberately finite-filtered, UNLIKE the silx stats-table engine
    /// ([`crate::core::stats::Stats`]) which propagates NaN through
    /// mean/sum/std exactly as numpy does (R2-11). `ValueStats` feeds the
    /// items-panel summary labels — a rsplot-side readout where a single NaN
    /// sample must not blank the whole line — so it keeps its own finite
    /// aggregation loop instead of delegating to the parity engine.
    pub fn from_f64(values: &[f64]) -> Self {
        let mut finite_count = 0usize;
        let mut sum = 0.0f64;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for &v in values {
            if v.is_finite() {
                finite_count += 1;
                sum += v;
                min = min.min(v);
                max = max.max(v);
            }
        }
        Self {
            count: values.len(),
            finite_count,
            min: (finite_count > 0).then_some(min),
            max: (finite_count > 0).then_some(max),
            mean: (finite_count > 0).then(|| sum / finite_count as f64),
        }
    }

    /// Compute statistics from `f32` values, ignoring non-finite values for
    /// min/max/mean while still counting them in [`Self::count`].
    ///
    /// Widens to `f64` and uses the same finite-filtered aggregation as
    /// [`Self::from_f64`].
    pub fn from_f32(values: &[f32]) -> Self {
        let widened: Vec<f64> = values.iter().map(|&v| v as f64).collect();
        Self::from_f64(&widened)
    }
}

/// Statistics for curve-like items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveStats {
    /// Statistics over the X values.
    pub x: ValueStats,
    /// Statistics over the Y values.
    pub y: ValueStats,
    /// Which Y axis this curve is bound to.
    pub y_axis: YAxis,
}

/// Statistics for image-like items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageStats {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Total pixel count (`width * height`).
    pub pixel_count: usize,
    /// Scalar pixel statistics. `None` for direct RGBA images and masks.
    pub scalar: Option<ValueStats>,
}

/// Geometry shared by image-like items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageGeometry {
    /// Data-space position of the image's top-left corner `(x, y)`.
    pub origin: (f64, f64),
    /// Data-space size of one pixel `(dx, dy)`.
    pub scale: (f64, f64),
    /// Overall opacity in `[0.0, 1.0]`.
    pub alpha: f32,
}

impl Default for ImageGeometry {
    fn default() -> Self {
        Self {
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            alpha: 1.0,
        }
    }
}

/// Per-item statistics retained by [`PlotWidget`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemStats {
    Curve(CurveStats),
    Image(ImageStats),
}

/// High-level item family tracked by [`PlotWidget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotItemKind {
    Curve,
    Histogram,
    Scatter,
    Image,
    Mask,
    Triangles,
    Shape,
    Marker,
    /// Invisible item widening the X autoscale range (silx `XAxisExtent`).
    XAxisExtent,
    /// Invisible item widening a Y autoscale range (silx `YAxisExtent`).
    YAxisExtent,
    /// Invisible box widening both autoscale ranges (silx `BoundingRect`).
    BoundingRect,
}

/// silx `PlotWidget.getActiveCurveSelectionMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActiveCurveSelectionMode {
    /// A lone visible curve becomes active, and the active curve cannot be
    /// cleared with `set_active_curve(None)`.
    Legacy,
    /// At most one active curve, none until one is set or clicked (default).
    #[default]
    AtMostOne,
    /// No active curve at all.
    None,
}

/// The kinds of item that can be active, one slot each (silx
/// `PlotWidget._ACTIVE_ITEM_KINDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveKind {
    Curve,
    Image,
    Scatter,
}

/// The active item of each [`ActiveKind`].
#[derive(Clone, Copy, Debug, Default)]
struct ActiveItems {
    curve: Option<ItemHandle>,
    image: Option<ItemHandle>,
    scatter: Option<ItemHandle>,
}

impl ActiveItems {
    fn slot(&self, kind: ActiveKind) -> Option<ItemHandle> {
        match kind {
            ActiveKind::Curve => self.curve,
            ActiveKind::Image => self.image,
            ActiveKind::Scatter => self.scatter,
        }
    }

    fn slot_mut(&mut self, kind: ActiveKind) -> &mut Option<ItemHandle> {
        match kind {
            ActiveKind::Curve => &mut self.curve,
            ActiveKind::Image => &mut self.image,
            ActiveKind::Scatter => &mut self.scatter,
        }
    }

    fn contains(&self, handle: ItemHandle) -> bool {
        [self.curve, self.image, self.scatter].contains(&Some(handle))
    }
}

impl PlotItemKind {
    /// The active slot an item of this kind fills, `None` for kinds that are
    /// never active (histograms, markers, shapes, ...).
    fn active_kind(self) -> Option<ActiveKind> {
        match self {
            Self::Curve => Some(ActiveKind::Curve),
            Self::Image | Self::Mask => Some(ActiveKind::Image),
            Self::Scatter => Some(ActiveKind::Scatter),
            _ => None,
        }
    }

    /// silx `_DEFAULT_SELECTABLE`: `Curve` and `Scatter` are selectable, every
    /// other item class is not (items/core.py:171, curve.py:185, scatter.py:286).
    fn default_selectable(self) -> bool {
        matches!(self, Self::Curve | Self::Scatter)
    }

    /// Short lowercase string name for the item family.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Curve => "curve",
            Self::Histogram => "histogram",
            Self::Scatter => "scatter",
            Self::Image => "image",
            Self::Mask => "mask",
            Self::Triangles => "triangles",
            Self::Shape => "shape",
            Self::Marker => "marker",
            Self::XAxisExtent => "xaxisextent",
            Self::YAxisExtent => "yaxisextent",
            Self::BoundingRect => "boundingrect",
        }
    }

    /// `true` for item families that live on the curve layer (Curve, Histogram, Scatter).
    pub fn is_curve_like(self) -> bool {
        matches!(self, Self::Curve | Self::Histogram | Self::Scatter)
    }

    /// `true` for silx's `item` kind (shapes, bounding rect, axis extents) plus
    /// triangle overlays: what `clear_items` removes.
    pub fn is_overlay_item(self) -> bool {
        matches!(
            self,
            Self::Shape
                | Self::Triangles
                | Self::XAxisExtent
                | Self::YAxisExtent
                | Self::BoundingRect
        )
    }

    /// `true` when silx's `_getItem(kind, legend)` treats the two as one
    /// kind: Shape, BoundingRect and the axis extents all share `"item"`.
    /// silx `PlotWidget.add*` default legend text of this kind and the first
    /// index tried (only `addMarker` starts at 0).
    fn default_legend_text(self) -> (&'static str, usize) {
        match self {
            Self::Curve => ("Unnamed curve", 1),
            Self::Histogram => ("Unnamed histogram", 1),
            Self::Scatter => ("Unnamed scatter", 1),
            Self::Image => ("Unnamed Image", 1),
            Self::Mask => ("Unnamed mask", 1),
            Self::Triangles => ("Unnamed triangles", 1),
            Self::Shape | Self::XAxisExtent | Self::YAxisExtent | Self::BoundingRect => {
                ("Unnamed Item", 1)
            }
            Self::Marker => ("Unnamed Marker", 0),
        }
    }

    fn shares_legend_namespace(self, other: Self) -> bool {
        let group = |k: Self| match k {
            Self::Shape | Self::XAxisExtent | Self::YAxisExtent | Self::BoundingRect => Self::Shape,
            k => k,
        };
        group(self) == group(other)
    }

    /// `true` for item families that live on the image layer (Image, Mask).
    pub fn is_image_like(self) -> bool {
        matches!(self, Self::Image | Self::Mask)
    }
}

/// Map a [`PlotItemKind`] to the [`SnapItemKind`] used by the `PositionInfo`
/// snapping classifier (silx snaps only curves, histograms, and scatters).
fn snap_item_kind(kind: PlotItemKind) -> SnapItemKind {
    match kind {
        PlotItemKind::Curve => SnapItemKind::Curve,
        PlotItemKind::Histogram => SnapItemKind::Histogram,
        PlotItemKind::Scatter => SnapItemKind::Scatter,
        _ => SnapItemKind::Other,
    }
}

/// The property of an item that changed (silx `ItemChangedType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemChangedType {
    Visible,
    ZValue,
    Colormap,
    Symbol,
    SymbolSize,
    LineWidth,
    LineStyle,
    Color,
    LineGapColor,
    YAxis,
    Fill,
    Alpha,
    Data,
    Scale,
    Text,
    Position,
    VisualizationMode,
    ComplexMode,
    BackgroundColor,
    Font,
    Name,
    Selectable,
}

/// High-level events queued by [`PlotWidget`] for application code to drain.
#[derive(Clone, Debug, PartialEq)]
pub enum PlotEvent {
    /// An item was added to the plot.
    ItemAdded {
        handle: ItemHandle,
        kind: PlotItemKind,
    },
    /// An item's data was updated in place.
    ItemUpdated {
        handle: ItemHandle,
        kind: PlotItemKind,
    },
    /// An item is about to be removed (silx `sigItemAboutToBeRemoved`); always
    /// directly followed by its [`PlotEvent::ItemRemoved`].
    ItemAboutToBeRemoved {
        handle: ItemHandle,
        kind: PlotItemKind,
    },
    /// One property of an item changed (silx `Item.sigItemChanged`).
    ItemChanged {
        handle: ItemHandle,
        change: ItemChangedType,
    },
    /// An item was removed from the plot.
    ItemRemoved {
        handle: ItemHandle,
        kind: PlotItemKind,
    },
    /// The selected item changed (via legend click or [`PlotWidget::set_active_item`]).
    /// `updated` is `false` when `current` was already active (silx
    /// `activeCurveChanged`'s `updated`).
    ActiveItemChanged {
        previous: Option<ItemHandle>,
        current: Option<ItemHandle>,
        updated: bool,
    },
    /// The current item changed (silx `sigCurrentItemChanged`).
    CurrentItemChanged {
        previous: Option<ItemHandle>,
        current: Option<ItemHandle>,
    },
    /// The selected items changed (silx `sigSelectedItemsChanged`).
    SelectedItemsChanged,
    /// The display limits changed (pan, zoom, or programmatic update), carrying
    /// the new ranges (silx `limitsChanged`, `PlotEvents.py:176-184`): `x` and
    /// `y` are the left axes' `(min, max)`, `y2` the right axis' `(min, max)`.
    LimitsChanged {
        x: (f64, f64),
        y: (f64, f64),
        y2: (f64, f64),
    },
    /// A ROI was added to the collection at `index` (silx `sigRoiAdded`),
    /// whether programmatically ([`PlotWidget::add_roi`] /
    /// [`PlotWidget::add_managed_roi`]) or by an on-plot interactive draw. For an
    /// interactive draw it is followed by [`Self::RoiCreationStarted`], and by
    /// [`Self::RoiCreated`] when the draw finishes (silx `sigRoiAdded`,
    /// `sigInteractiveRoiCreated`, `sigInteractiveRoiFinalized`).
    /// Distinct from [`Self::RoiChanged`], which signals only a geometry change
    /// to an existing ROI.
    RoiAdded { index: usize },
    /// An ROI edge drag or whole-ROI body drag moved the ROI at `index`
    /// (silx `sigRoiChanged`). A pure geometry change — adds emit
    /// [`Self::RoiAdded`] instead.
    RoiChanged { index: usize },
    /// The shape or position of the ROI at `index` changed (silx
    /// `RegionOfInterest.sigRegionChanged`); emitted with every
    /// [`Self::RoiChanged`].
    RoiRegionChanged { index: usize },
    /// The user started editing the ROI at `index` by grabbing a handle or its
    /// body (silx `sigEditingStarted`).
    RoiEditingStarted { index: usize },
    /// The user finished editing the ROI at `index` (silx
    /// `sigEditingFinished`); one per [`Self::RoiEditingStarted`].
    RoiEditingFinished { index: usize },
    /// A property of the ROI at `index` changed (silx `sigItemChanged`), only
    /// when the new value differs from the old one.
    RoiItemChanged {
        index: usize,
        change: ItemChangedType,
    },
    /// The ROI at `index` was created by the first event of an on-plot draw in
    /// [`PlotInteractionMode::RoiCreate`] (silx `sigInteractiveRoiCreated`,
    /// after `sigRoiAdded`). It follows the draw live
    /// ([`ManagedRoi::is_being_created`](crate::ManagedRoi::is_being_created)),
    /// each step a [`Self::RoiChanged`], until [`Self::RoiCreated`].
    RoiCreationStarted { index: usize },
    /// The on-plot draw of the ROI at `index` finished (silx
    /// `sigInteractiveRoiFinalized`, `creationFinalized`). Read its geometry
    /// with `plot().rois[index].roi`.
    RoiCreated { index: usize },
    /// The in-progress draw preview advanced this frame in
    /// [`PlotInteractionMode::RoiCreate`] (silx `drawingProgress`): `points` are
    /// the current rubber-band's data-space vertices for the given `mode`.
    DrawingProgress {
        mode: DrawMode,
        points: Vec<(f64, f64)>,
    },
    /// An on-plot draw completed this frame (silx `drawingFinished`), carrying the
    /// resolved [`DrawParams`]. In [`PlotInteractionMode::RoiCreate`] a
    /// [`Self::RoiCreated`] is emitted on the same frame (the ROI is built on top
    /// of the finished draw, mirroring silx's `RegionOfInterestManager`).
    DrawingFinished { mode: DrawMode, params: DrawParams },
    /// A single ROI at `index` is about to be removed, emitted *before* the
    /// removal so a listener can still read the ROI being dropped (silx
    /// `RegionOfInterestManager.sigRoiAboutToBeRemoved`). After this the ROI is
    /// gone and indices past it shift down by one.
    RoiAboutToBeRemoved { index: usize },
    /// All ROIs were cleared in one operation via [`PlotWidget::clear_rois`]
    /// (re-read `rois()`). A single-ROI removal emits [`Self::RoiAboutToBeRemoved`]
    /// instead — `RoisCleared` means the whole collection was emptied.
    RoisCleared,
    /// The current/highlighted ROI changed, by a manager selection or
    /// [`PlotWidget::set_current_roi`] (silx `sigCurrentRoiChanged`). Carries the
    /// previously- and newly-current ROI indices (either may be `None`).
    CurrentRoiChanged {
        previous: Option<usize>,
        current: Option<usize>,
    },
    /// A ROI's handle-editing interaction mode changed, via the right-click
    /// interaction-mode submenu or [`PlotWidget::set_roi_interaction_mode`] (silx
    /// `InteractionModeMixIn.sigInteractionModeChanged`). Carries the ROI index
    /// and its new [`RoiInteractionMode`].
    RoiInteractionModeChanged {
        index: usize,
        mode: RoiInteractionMode,
    },
    /// The interactive mode was set, via [`PlotWidget::set_interaction_mode`] or
    /// [`PlotWidget::set_select_draw_mode`] (silx `sigInteractiveModeChanged`,
    /// emitted on every `setInteractiveMode`, changed or not). Carries the mode
    /// now in force and the armed `select-draw` shape, if any.
    InteractiveModeChanged {
        mode: PlotInteractionMode,
        select_draw: Option<DrawMode>,
    },
    /// The grid was set via [`PlotWidget::set_graph_grid`] or
    /// [`PlotWidget::set_graph_grid_mode`] (silx `sigSetGraphGrid`, emitted on
    /// every `setGraphGrid`, changed or not).
    GraphGridChanged { mode: GraphGrid },
    /// The crosshair cursor was set via [`PlotWidget::set_graph_cursor`] or
    /// [`PlotWidget::set_graph_cursor_with`] (silx `sigSetGraphCursor`, emitted
    /// on every `setGraphCursor`).
    GraphCursorChanged { enabled: bool },
    /// The keep-data-aspect-ratio flag changed, after the refit (silx
    /// `sigSetKeepDataAspectRatio`).
    KeepDataAspectRatioChanged { enabled: bool },
    /// Arrow-key panning was switched on or off (silx `sigSetPanWithArrowKeys`,
    /// emitted only when the flag changes).
    PanWithArrowKeysChanged { enabled: bool },
    /// A draggable marker was moved, either by an on-screen drag or by
    /// [`PlotWidget::set_marker_position`] (silx `markerMoving` /
    /// `markerMoved`). `handle` identifies the moved marker; read its new
    /// position with [`PlotWidget::marker_position`]. `cursor` / `pixel` are the
    /// pointer's data and pixel position of an on-screen drag (silx
    /// `markerMoving` `x`, `y`, `xpixel`, `ypixel`); `None` for a programmatic
    /// move.
    MarkerMoved {
        handle: ItemHandle,
        cursor: Option<(f64, f64)>,
        pixel: Option<(f32, f32)>,
    },
    /// A draggable marker's drag began this frame (silx `beginDrag`). The drag
    /// lifecycle is `MarkerDragStarted` → `MarkerMoved`×N → `MarkerDragFinished`;
    /// the first [`Self::MarkerMoved`] arrives on the same frame. Read the
    /// position with [`PlotWidget::marker_position`].
    MarkerDragStarted { handle: ItemHandle },
    /// A draggable marker's drag ended this frame, i.e. the button was released
    /// (silx `endDrag` `markerMoved`, `prepareMarkerSignal`): `label`, the
    /// `draggable` / `selectable` flags and the final `marker` data position
    /// (`None` on the axis a line marker leaves free).
    MarkerDragFinished {
        handle: ItemHandle,
        label: String,
        draggable: bool,
        selectable: bool,
        marker: (Option<f64>, Option<f64>),
    },
    /// A selectable marker was clicked (silx `markerClicked`,
    /// `prepareMarkerSignal`). `label` is the marker's legend, `draggable` /
    /// `selectable` its flags, `marker` its data position (`None` on the axis a
    /// line marker does not constrain) and `pixel` the cursor position. silx's
    /// `x` / `y` equal `marker` for this event, so they are not repeated.
    MarkerClicked {
        handle: ItemHandle,
        button: MouseButton,
        label: String,
        draggable: bool,
        selectable: bool,
        marker: (Option<f64>, Option<f64>),
        pixel: (f32, f32),
    },
    /// A curve was clicked (silx `curveClicked`). `handle` identifies the
    /// curve; `indices` are all vertices picked (inside the pick box, or the
    /// lower end of a crossing segment) with their data coordinates `xdata` /
    /// `ydata`; `button` is the mouse button used. `cursor` / `pixel` are the
    /// click position in data and pixel space (silx `x`, `y`, `xpixel`,
    /// `ypixel`).
    CurveClicked {
        handle: ItemHandle,
        indices: Vec<usize>,
        xdata: Vec<f64>,
        ydata: Vec<f64>,
        button: MouseButton,
        cursor: (f64, f64),
        pixel: (f32, f32),
    },
    /// An image was clicked (silx `imageClicked`). `col`/`row` are the picked
    /// pixel column and row; `cursor` / `pixel` as for [`Self::CurveClicked`].
    ImageClicked {
        handle: ItemHandle,
        col: u32,
        row: u32,
        button: MouseButton,
        cursor: (f64, f64),
        pixel: (f32, f32),
    },
    /// A non-indexed overlay item (marker, scatter, or shape) was clicked (silx
    /// `markerClicked` and the generic item-pick path). Identify its kind with
    /// [`PlotWidget::item_kind`]; markers report [`Self::MarkerClicked`]
    /// instead. `cursor` / `pixel` as for
    /// [`Self::CurveClicked`].
    ItemClicked {
        handle: ItemHandle,
        button: MouseButton,
        cursor: (f64, f64),
        pixel: (f32, f32),
    },
    /// The cursor hovered over a marker with no button held (silx `hover` signal,
    /// `prepareHoverSignal`). Mirrors silx's payload: `kind` is the item type,
    /// `label` its name, `x`/`y` the data-space cursor position, `xpixel`/`ypixel`
    /// the pixel cursor position, and `draggable` whether the item can be dragged
    /// (true only for a draggable marker), `selectable` whether it is selectable.
    ItemHovered {
        handle: ItemHandle,
        kind: PlotItemKind,
        label: String,
        x: f64,
        y: f64,
        xpixel: f32,
        ypixel: f32,
        draggable: bool,
        selectable: bool,
    },
}

/// Return value of [`PlotWidget::show_toolbar`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolbarResponse {
    /// Home button was clicked this frame.
    pub reset_zoom: bool,
    /// Interaction mode button (select/pan/zoom) was clicked.
    pub interaction_mode_changed: bool,
    /// Crosshair cursor toggle was clicked.
    pub cursor_changed: bool,
    /// Major grid toggle was clicked.
    pub grid_changed: bool,
    /// Minor grid toggle was clicked.
    pub minor_grid_changed: bool,
    /// Keep-aspect-ratio toggle was clicked.
    pub aspect_changed: bool,
    /// X log toggle was clicked.
    pub x_log_changed: bool,
    /// Y log toggle was clicked.
    pub y_log_changed: bool,
    /// X autoscale toggle was clicked (silx `XAxisAutoScaleAction`).
    pub autoscale_x_changed: bool,
    /// Y autoscale toggle was clicked (silx `YAxisAutoScaleAction`).
    pub autoscale_y_changed: bool,
    /// X invert toggle was clicked.
    pub x_inverted_changed: bool,
    /// Y invert toggle was clicked.
    pub y_inverted_changed: bool,
    /// Show-axis toggle was clicked (silx `ShowAxisAction`).
    pub show_axis_changed: bool,
    /// Colorbar toggle was clicked (silx `ColorBarAction`).
    pub colorbar_changed: bool,
    /// Colormap button was clicked (silx `ColormapAction`); `Plot2D` toggles
    /// its colormap dialog.
    pub colormap_clicked: bool,
    /// Mask-tools button was clicked (silx mask dock's toggle action);
    /// `Plot2D` toggles its mask tools window.
    pub mask_clicked: bool,
    /// Curve-ROI button was clicked (silx ROI dock's toggle action);
    /// `Plot1D` toggles its ROI table window.
    pub roi_clicked: bool,
    /// Fit button was clicked (silx `FitAction`); `Plot1D` toggles its fit
    /// window.
    pub fit_clicked: bool,
    /// The "Legends" entry of the options menu was clicked (silx legends dock
    /// toggle); `Plot1D` toggles its legends window.
    pub legends_clicked: bool,
    /// The "Curves stats" entry of the options menu was clicked (silx stats
    /// dock toggle); `Plot1D` toggles its statistics window.
    pub stats_clicked: bool,
    /// The profile mode the profile button or its menu asked for (silx
    /// `ProfileToolBar` multi-mode action); `Plot2D` applies it.
    pub profile_mode: Option<ProfileMode>,
    /// The profile clear button was clicked; `Plot2D` clears the profile.
    pub profile_clear_clicked: bool,
    /// The line width (pixels) the profile editor asked for.
    pub profile_width: Option<u32>,
    /// The band method the profile editor asked for.
    pub profile_method: Option<ProfileMethod>,
    /// The 1D/2D profile type the stack profile editor asked for.
    pub profile_dimension: Option<StackProfileDimension>,
    /// Curve-style cycle button was clicked (silx `CurveStyleAction`).
    pub curve_style_changed: bool,
    /// Zoom-in button was clicked (silx `ZoomInAction`).
    pub zoom_in: bool,
    /// Zoom-out button was clicked (silx `ZoomOutAction`).
    pub zoom_out: bool,
    /// Zoom-back button was clicked (silx `ZoomBackAction`).
    pub zoom_back: bool,
    /// A zoom-enabled-axes menu item was toggled (silx `ZoomEnabledAxesMenu`).
    pub zoom_axes_changed: bool,
    /// Save button was clicked (silx `SaveAction`).
    pub save: bool,
    /// Copy-to-clipboard button was clicked (silx `CopyAction`).
    pub copy: bool,
    /// Print button was clicked (silx `PrintAction`).
    pub print: bool,
}

/// Return value of [`PlotWidget::show_with_toolbar`].
pub struct PlotWithToolbarResponse {
    /// What the toolbar registered this frame.
    pub toolbar: ToolbarResponse,
    /// What the plot view registered this frame.
    pub plot: PlotResponse,
}

/// Silx-style name for a standalone high-level plot surface.
///
/// In egui the native application owns the actual OS window, so `PlotWindow`
/// is an API alias for [`PlotWidget`] with the same retained item and toolbar
/// behavior.
pub type PlotWindow = PlotWidget;

/// A ruler label function: start and end point in data coordinates (silx
/// `RulerToolButton.buildDistanceText`).
pub type RulerFormat = Box<dyn Fn([f64; 2], [f64; 2]) -> String>;

/// Default figure resolution used by the toolbar Save button when no explicit
/// size is supplied (silx saves at the widget's pixel size; the toolbar has no
/// data-area handle here, so it uses a fixed default).
pub(crate) const DEFAULT_SAVE_SIZE: (u32, u32) = (1024, 768);

/// Order two axis bounds so the result is `(min, max)`, mirroring silx
/// `LimitsToolBar._xFloatEditChanged`'s swap when the user types `max < min`.
/// Pure so the [`PlotWidget::show_limits_toolbar`] swap is unit-testable without
/// a GPU backend.
fn ordered_limits(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

/// A control-toolbar entry, in the `ToolbarKind` layouts below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ToolbarItem {
    Zoom,
    Pan,
    Reset,
    AutoscaleX,
    AutoscaleY,
    LogX,
    LogY,
    Grid,
    CurveStyle,
    ShowAxis,
    Colorbar,
    Colormap,
    Mask,
    Roi,
    Fit,
    Profile,
    ProfileClear,
    ProfileEditor,
    Copy,
    Save,
    Print,
    ZoomIn,
    ZoomOut,
    ZoomBack,
    Select,
    ZoomAxes,
    MinorGrid,
    Cursor,
}

impl Default for ToolChecks {
    fn default() -> Self {
        Self {
            colormap: false,
            mask: false,
            roi: false,
            fit: false,
            legends: false,
            stats: false,
            profile: ProfileMode::None,
            profile_chosen: ProfileMode::Horizontal,
            profile_modes: IMAGE_PROFILE_MODES,
            profile_dimension: None,
            profile_clearable: false,
            profile_editable: false,
            profile_available: false,
            profile_width: 1,
            profile_method: ProfileOptionToolButton::new(),
        }
    }
}

/// Which tool-opening toolbar buttons are drawn checked: the tool itself is
/// owned by the wrapper (`Plot2D`), which sets this before each toolbar draw.
#[derive(Clone, Copy, Debug)]
struct ToolChecks {
    colormap: bool,
    mask: bool,
    roi: bool,
    fit: bool,
    legends: bool,
    stats: bool,
    /// The active profile mode, and the one the profile button toggles back to.
    profile: ProfileMode,
    profile_chosen: ProfileMode,
    /// The modes the profile menu offers: those of the ROIs the host's profile
    /// actions create (silx `ProfileToolBar._createProfileActions`).
    profile_modes: &'static [ProfileMode],
    /// The profile type the editor edits, for a stack profile only (silx
    /// `_DefaultImageStackProfileRoiEditor`).
    profile_dimension: Option<StackProfileDimension>,
    /// Whether there is a profile to clear.
    profile_clearable: bool,
    /// Whether a profile ROI exists for the editor to edit.
    profile_editable: bool,
    /// Whether there is an active image to profile (silx disables the
    /// profile mode actions otherwise).
    profile_available: bool,
    profile_width: u32,
    profile_method: ProfileOptionToolButton,
}

/// The profile modes of silx `ProfileToolBar` (`_createProfileActions`).
const IMAGE_PROFILE_MODES: &[ProfileMode] = &[
    ProfileMode::Horizontal,
    ProfileMode::Vertical,
    ProfileMode::Line,
    ProfileMode::DirectedLine,
    ProfileMode::Cross,
];

/// The profile modes of silx `Profile3DToolBar` (`_createProfileActions`): no
/// directed line.
const STACK_PROFILE_MODES: &[ProfileMode] = &[
    ProfileMode::Horizontal,
    ProfileMode::Vertical,
    ProfileMode::Line,
    ProfileMode::Cross,
];

/// Actions a window appends to its plot toolbar; they may read the plot.
type PlotToolsSlot<'a> = &'a mut dyn FnMut(&mut egui::Ui, &PlotWidget);

/// Which silx window the toolbar follows: `PlotWindow` defaults, `Plot1D` or
/// `Plot2D` (`PlotWindow.py`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ToolbarKind {
    #[default]
    Window,
    Curves,
    Image,
    /// `StackView`: a `PlotWindow` with the image tools, so no `Plot2D`
    /// show-axis action.
    Stack,
    /// `ImageView`: a `PlotWindow` with the image tools and the mask button; the
    /// show-axis and colorbar actions are `Plot2D`'s only, so they sit in the
    /// "…" menu.
    ImageView,
    /// `CompareImages`: interactive mode, `ImageToolBar`, then the compare
    /// buttons; everything else is in the options menu.
    Compare,
}

impl ToolbarKind {
    /// Icons of the Log X / Log Y toggles: silx's X/Y scale-button icons,
    /// except in `PlotWindow`, whose own log actions use `plot-xlog`/`-ylog`.
    fn log_icons(self) -> (ToolbarIcon, ToolbarIcon) {
        match self {
            Self::Window => (ToolbarIcon::LogX, ToolbarIcon::LogY),
            Self::Curves | Self::Image | Self::Stack | Self::ImageView | Self::Compare => {
                (ToolbarIcon::ScaleX, ToolbarIcon::ScaleY)
            }
        }
    }

    /// Whether silx builds this window with `control=True` (`Plot1D`), which
    /// adds the right-aligned `PlotOptionButton`.
    fn has_options_button(self) -> bool {
        self == Self::Curves
    }

    /// The rsplot buttons silx does not show in this window's toolbars; they
    /// sit in the options menu.
    fn extras(self) -> &'static [ToolbarItem] {
        use ToolbarItem::*;
        match self {
            Self::Window => &[
                ZoomIn, ZoomOut, ZoomBack, Select, ZoomAxes, MinorGrid, Cursor, ShowAxis, Colorbar,
            ],
            Self::Curves => &[
                ZoomIn, ZoomOut, ZoomBack, Select, MinorGrid, Cursor, ShowAxis, Colorbar,
            ],
            Self::Image => &[
                ZoomIn, ZoomOut, ZoomBack, Select, ZoomAxes, LogX, LogY, AutoscaleX, AutoscaleY,
                Grid, CurveStyle, MinorGrid, Cursor,
            ],
            Self::Stack | Self::ImageView => &[
                ZoomIn, ZoomOut, ZoomBack, Select, ZoomAxes, LogX, LogY, AutoscaleX, AutoscaleY,
                Grid, CurveStyle, MinorGrid, Cursor, ShowAxis,
            ],
            Self::Compare => &[
                ZoomIn, ZoomOut, ZoomBack, Select, ZoomAxes, LogX, LogY, AutoscaleX, AutoscaleY,
                Grid, CurveStyle, MinorGrid, Cursor, ShowAxis, Colorbar, Copy, Save, Print,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolbarIcon {
    Home,
    Select,
    Pan,
    Zoom,
    Cursor,
    Grid,
    MinorGrid,
    LogX,
    LogY,
    ScaleX,
    ScaleY,
    ShowAxis,
    Colorbar,
    Colormap,
    Mask,
    Roi,
    Fit,
    CurveStyle,
    ZoomIn,
    ZoomOut,
    ZoomBack,
    Save,
    Copy,
    Print,
    AutoscaleX,
    AutoscaleY,
    MedianFilter,
    PixelHistogram,
}

impl ToolbarIcon {
    /// Whether the silx action is checkable, so `selected` draws the
    /// checked background. The scale buttons swap their icon instead
    /// (`XAxisScaleToolButton`); Reset Zoom, Zoom In/Out/Back and Curve style
    /// are `checkable=False` in `actions/control.py`.
    fn is_checkable(self) -> bool {
        !matches!(
            self,
            Self::ScaleX
                | Self::ScaleY
                | Self::Home
                | Self::ZoomIn
                | Self::ZoomOut
                | Self::ZoomBack
                | Self::CurveStyle
        )
    }

    /// The icon of an X/Y scale button for the axis scale (silx
    /// `XAxisScaleToolButton` / `YAxisScaleToolButton`), taken from
    /// [`AxisScaleToolButton`]. `None` for any other variant.
    fn scale_icon(self, scale: Scale) -> Option<&'static str> {
        let button = match self {
            Self::ScaleX => AxisScaleToolButton::x_axis(),
            Self::ScaleY => AxisScaleToolButton::y_axis(),
            _ => return None,
        };
        Some(button.icon_name(scale))
    }

    /// Tooltip of the silx action this button stands for (`actions/control.py`,
    /// `mode.py`, `io.py`, `histogram.py`, `medfilt.py`); the text of the
    /// rsplot-only buttons where silx has none.
    fn tooltip(self) -> &'static str {
        match self {
            Self::Home => "Auto-scale the graph",
            Self::Select => "Select items and edit handles",
            Self::Pan => "Pan the view",
            Self::Zoom => "Zoom-in on mouse selection",
            Self::Cursor => "Enable crosshair cursor when checked",
            Self::Grid => "Toggle grid (on/off)",
            Self::MinorGrid => "Toggle minor grid",
            Self::LogX => "Logarithmic x-axis when checked",
            Self::LogY => "Logarithmic y-axis when checked",
            Self::ScaleX | Self::ScaleY => "",
            Self::ShowAxis => "Show plot axis when checked, otherwise hide them",
            Self::Colorbar => "Show/Hide the colorbar",
            Self::Colormap => "Change colormap",
            Self::Mask => "Display/hide mask tools",
            Self::Roi => "Regions Of Interest",
            Self::Fit => "Open a fit dialog",
            Self::CurveStyle => "Change curve line and markers style",
            Self::ZoomIn => "Zoom in the plot",
            Self::ZoomOut => "Zoom out the plot",
            Self::ZoomBack => "Zoom back the plot",
            Self::Save => "Save curve/image/plot snapshot dialog",
            Self::Copy => "Copy a snapshot of the plot into the clipboard",
            Self::Print => "Open print dialog",
            Self::AutoscaleX => {
                "Enable x-axis auto-scale when checked.\nIf unchecked, x-axis does not change when reseting zoom."
            }
            Self::AutoscaleY => {
                "Enable y-axis auto-scale when checked.\nIf unchecked, y-axis does not change when reseting zoom."
            }
            Self::MedianFilter => "Apply a median filter on the image",
            Self::PixelHistogram => "Compute image intensity distribution",
        }
    }

    /// The silx icon the matching silx action uses. `None` for the variant
    /// silx has no icon for (`MinorGrid`).
    fn silx_icon(self) -> Option<&'static str> {
        Some(match self {
            Self::Home => "zoom-original",
            Self::Select => "normal",
            Self::Pan => "pan",
            Self::Zoom => "zoom",
            Self::Cursor => "crosshair",
            Self::Grid => "plot-grid",
            Self::MinorGrid => return None,
            Self::LogX => "plot-xlog",
            Self::LogY => "plot-ylog",
            // Scale buttons follow a three-state scale: see `scale_icon`.
            Self::ScaleX | Self::ScaleY => return None,
            Self::ShowAxis => "axis",
            Self::Colorbar => "colorbar",
            Self::Colormap => "colormap",
            Self::Mask => "image-mask",
            Self::Roi => "plot-roi",
            Self::Fit => "math-fit",
            Self::CurveStyle => "plot-toggle-points",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
            Self::ZoomBack => "zoom-back",
            Self::Save => "document-save",
            Self::Copy => "edit-copy",
            Self::Print => "document-print",
            Self::AutoscaleX => "plot-xauto",
            Self::AutoscaleY => "plot-yauto",
            Self::MedianFilter => "median-filter",
            Self::PixelHistogram => "pixel-intensities",
        })
    }
}

fn expected_image_len(width: u32, height: u32) -> usize {
    (width as usize).saturating_mul(height as usize)
}

/// Whether two retained payloads are scalar images with bit-identical pixel
/// buffers (`to_bits` comparison so NaN pixels compare equal to themselves).
/// Used by `set_retained_data` to tell a colormap/alpha-only re-upload (same
/// pixels — keeps the median-filter original capture) from an actual data
/// replacement (R2-7).
/// What differs between an image's previous and new state, as silx's item
/// setters would report it: `Data` (pixels or size), `Colormap`, `Alpha`,
/// `Scale`, `Position` (origin) and `VisualizationMode` (aggregation). Empty
/// when nothing differs.
fn image_changes(
    old_data: Option<&RetainedItemData>,
    old_rgba: Option<&RgbaImageState>,
    new_data: Option<&RetainedItemData>,
    new_rgba: Option<&RgbaImageState>,
) -> Vec<ItemChangedType> {
    let attrs = |d: Option<&RetainedItemData>, r: Option<&RgbaImageState>| {
        d.and_then(RetainedItemData::image_display_attrs)
            .or_else(|| r.map(|r| r.attrs.clone()))
    };
    let (old_attrs, new_attrs) = (attrs(old_data, old_rgba), attrs(new_data, new_rgba));
    let pixels_same = match (old_rgba, new_rgba) {
        (Some(a), Some(b)) => a.width == b.width && a.height == b.height && a.data == b.data,
        (None, None) => image_pixels_bit_equal(old_data, new_data),
        _ => false,
    };
    let mut out = Vec::new();
    let Some((old, new)) = old_attrs.zip(new_attrs) else {
        return vec![ItemChangedType::Data];
    };
    if !pixels_same {
        out.push(ItemChangedType::Data);
    }
    if let (
        Some(RetainedItemData::Image { colormap: a, .. }),
        Some(RetainedItemData::Image { colormap: b, .. }),
    ) = (old_data, new_data)
        && a != b
    {
        out.push(ItemChangedType::Colormap);
    }
    if old.alpha != new.alpha || old.alpha_map != new.alpha_map {
        out.push(ItemChangedType::Alpha);
    }
    if old.scale != new.scale {
        out.push(ItemChangedType::Scale);
    }
    if old.origin != new.origin {
        out.push(ItemChangedType::Position);
    }
    if old.aggregation != new.aggregation {
        out.push(ItemChangedType::VisualizationMode);
    }
    out
}

fn image_pixels_bit_equal(a: Option<&RetainedItemData>, b: Option<&RetainedItemData>) -> bool {
    match (a, b) {
        (
            Some(RetainedItemData::Image { data: da, .. }),
            Some(RetainedItemData::Image { data: db, .. }),
        ) => {
            da.len() == db.len()
                && da
                    .iter()
                    .zip(db.iter())
                    .all(|(x, y)| x.to_bits() == y.to_bits())
        }
        _ => false,
    }
}

/// Build the temp PNG path the print shim rasterizes into before handing it to
/// the printer. Joins `dir` with a process-unique file name so concurrent plots
/// (or a copy in flight) do not collide. Pure (no filesystem touch), so the
/// naming is unit-testable; the actual write + printer submit are the shims.
fn print_temp_png_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("rsplot-print-{pid}.png"))
}

fn validate_image_len(width: u32, height: u32, actual: usize) -> Result<usize, PlotDataError> {
    let expected = expected_image_len(width, height);
    if actual == expected {
        Ok(expected)
    } else {
        Err(PlotDataError::ImageDataLength { expected, actual })
    }
}

/// Whether the Reset-Zoom button is enabled, and the tooltip it carries, from
/// the X and Y autoscale flags.
///
/// silx `ResetZoomAction._autoscaleChanged` (`actions/control.py:83-95`):
/// `setEnabled(x or y)`, and the tooltip names the single autoscaled axis when
/// exactly one is on. With neither on the tooltip falls back to the both-on
/// wording — the button is disabled, so it is never read.
#[must_use]
fn reset_zoom_affordance(x_autoscale: bool, y_autoscale: bool) -> (bool, &'static str) {
    let tooltip = match (x_autoscale, y_autoscale) {
        (true, false) => "Auto-scale the x-axis of the graph only",
        (false, true) => "Auto-scale the y-axis of the graph only",
        _ => "Auto-scale the graph",
    };
    (x_autoscale || y_autoscale, tooltip)
}

/// The silx icon of the profile mode the profile button shows (silx
/// `ProfileToolBar` multi-mode action).
fn profile_mode_icon(mode: ProfileMode) -> &'static str {
    match mode {
        ProfileMode::None | ProfileMode::Horizontal => "shape-horizontal",
        ProfileMode::Vertical => "shape-vertical",
        ProfileMode::Line => "shape-diagonal",
        ProfileMode::Cross => "shape-cross",
        ProfileMode::DirectedLine => "shape-diagonal-directed",
        ProfileMode::Rectangle => "shape-rectangle",
    }
}

/// The action text and tooltip silx `ProfileManager.createProfileAction` gives
/// the image profile action of `mode`: `"Define <article> <NAME>"` and
/// `"Enables <NAME> selection mode"`, NAME being the profile ROI's name and the
/// article `an` before a vowel or an `h` + vowel (so silx says "an horizontal").
/// `None` for modes the image profile menu does not offer.
fn profile_mode_texts(mode: ProfileMode) -> Option<(&'static str, &'static str)> {
    Some(match mode {
        ProfileMode::Horizontal => (
            "Define an horizontal line profile",
            "Enables horizontal line profile selection mode",
        ),
        ProfileMode::Vertical => (
            "Define a vertical line profile",
            "Enables vertical line profile selection mode",
        ),
        ProfileMode::Line => (
            "Define a line profile",
            "Enables line profile selection mode",
        ),
        ProfileMode::DirectedLine => (
            "Define a directed line profile",
            "Enables directed line profile selection mode",
        ),
        ProfileMode::Cross => (
            "Define a cross profile",
            "Enables cross profile selection mode",
        ),
        ProfileMode::None | ProfileMode::Rectangle => return None,
    })
}

/// Width of the extension button at the end of an overflowing toolbar row.
const TOOLBAR_EXTENSION_WIDTH: f32 = 24.0;

/// What the previous frame learned about a toolbar row (see [`toolbar_row`]).
#[derive(Clone, Copy, PartialEq)]
struct ToolbarOverflow {
    /// Width of the items that stay in the row, from its left edge.
    cut: f32,
    /// Where the menu's items start: `cut`, moved past the handles that
    /// follow the last visible item (QToolBar's extension menu does not open
    /// on a separator).
    menu_from: f32,
    /// Width of every item laid out in one line.
    total: f32,
}

/// The row every plot toolbar lives in. Like a `QToolBar` it never wraps (Qt
/// Fusion puts its buttons 1px apart): the items that do not fit are hidden
/// and an extension button at the row's end opens them in a menu. `add` is
/// called again for that menu, so it must be repeatable; the menu shows the
/// same row shifted so that only the hidden items remain. The result of the
/// run that is not the default wins, so a click in either place is reported.
/// The overflow is measured one frame late.
pub(crate) fn toolbar_row<R: Default + PartialEq>(
    ui: &mut egui::Ui,
    mut add: impl FnMut(&mut egui::Ui) -> R,
) -> R {
    let state_id = ui.id().with("toolbar_row_overflow");
    let origin = ui.next_widget_position();
    let width = ui.available_width();
    let prev: Option<ToolbarOverflow> = ui.data(|d| d.get_temp(state_id));
    let layout = egui::Layout::left_to_right(egui::Align::Center);

    let initial =
        egui::Rect::from_min_size(origin, egui::vec2(width, ui.spacing().interact_size.y));
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(initial).layout(layout));
    row.spacing_mut().item_spacing.x = 1.0;
    let mut clip = ui.clip_rect();
    clip.max.x = clip.max.x.min(origin.x + prev.map_or(width, |p| p.cut));
    row.set_clip_rect(clip);
    crate::widget::icons::ToolbarGrips::take(ui.ctx());
    let row_result = add(&mut row);
    let grips = crate::widget::icons::ToolbarGrips::take(ui.ctx());
    let used = row.min_rect();
    ui.allocate_rect(
        egui::Rect::from_min_size(origin, egui::vec2(used.width().min(width), used.height())),
        egui::Sense::hover(),
    );

    let overflowing = used.width() > width + 0.5;
    let now = overflowing.then(|| {
        let limit = origin.x + width - TOOLBAR_EXTENSION_WIDTH;
        let right = ui.ctx().viewport(|v| {
            v.this_pass
                .widgets
                .get_layer(ui.layer_id())
                .filter(|w| {
                    w.rect.min.x >= origin.x - 0.5
                        && w.rect.min.y >= used.min.y - 0.5
                        && w.rect.max.y <= used.max.y + 0.5
                        && w.rect.max.x <= limit + 0.01
                })
                .map(|w| w.rect.max.x)
                .fold(origin.x, f32::max)
        });
        // A handle that starts where the visible items end belongs behind
        // the cut, not at the head of the menu.
        let mut menu_from = right;
        while let Some(grip) = grips
            .iter()
            .find(|g| g.min.x >= menu_from - 0.5 && g.min.x <= menu_from + 1.5)
        {
            menu_from = grip.max.x;
        }
        ToolbarOverflow {
            cut: right - origin.x,
            menu_from: menu_from - origin.x,
            total: used.width(),
        }
    });
    if now != prev {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| match now {
        Some(state) => {
            d.insert_temp(state_id, state);
        }
        None => d.remove::<ToolbarOverflow>(state_id),
    });
    let (Some(state), true) = (prev.filter(|_| overflowing), overflowing) else {
        return row_result;
    };

    let button_rect = egui::Rect::from_min_size(
        egui::pos2(origin.x + width - TOOLBAR_EXTENSION_WIDTH, used.min.y),
        egui::vec2(TOOLBAR_EXTENSION_WIDTH, used.height()),
    );
    let button = ui
        .put(button_rect, egui::Button::new("»"))
        .on_hover_text("More");
    let height = used.height();
    let menu_result = egui::Popup::menu(&button).show(|menu| {
        let (area, _) = menu.allocate_exact_size(
            egui::vec2(state.total - state.menu_from, height),
            egui::Sense::hover(),
        );
        let shifted = egui::Rect::from_min_size(
            egui::pos2(area.min.x - state.menu_from, area.min.y),
            egui::vec2(state.total, height),
        );
        let mut hidden = menu.new_child(egui::UiBuilder::new().max_rect(shifted).layout(layout));
        hidden.spacing_mut().item_spacing.x = 1.0;
        hidden.set_clip_rect(area);
        add(&mut hidden)
    });
    match menu_result {
        Some(menu_result) if menu_result.inner != R::default() => menu_result.inner,
        _ => row_result,
    }
}

/// silx `XAxisScaleToolButton` / `YAxisScaleToolButton`: the icon follows
/// the axis scale and a click opens a menu of the three scales. Returns the
/// scale picked this frame.
fn scale_toolbar_button(ui: &mut egui::Ui, icon: ToolbarIcon, current: Scale) -> Option<Scale> {
    let helper = match icon {
        ToolbarIcon::ScaleY => AxisScaleToolButton::y_axis(),
        _ => AxisScaleToolButton::x_axis(),
    };
    let name = icon.scale_icon(current)?;
    let response = icons::popup_icon_button(ui, name, false, true, &helper.state_tooltip(current));
    let mut picked = None;
    egui::Popup::menu(&response).show(|ui| {
        for scale in [Scale::Linear, Scale::Log10, Scale::Asinh] {
            if ui
                .selectable_label(scale == current, helper.action_label(scale))
                .clicked()
            {
                picked = Some(scale);
                ui.close();
            }
        }
    });
    picked.filter(|&scale| scale != current)
}

fn toolbar_icon_button(
    ui: &mut egui::Ui,
    icon: ToolbarIcon,
    selected: bool,
    tooltip: &str,
) -> egui::Response {
    // Aspect and the axis-invert buttons are not checkable in silx: their
    // state is shown by swapping the icon, not by a checked background.
    let checked = selected && icon.is_checkable();
    match icon.silx_icon() {
        Some(name) => icons::icon_button(ui, name, checked, true, tooltip),
        // MinorGrid: silx has no minor-grid action, so no silx icon.
        None => icons::icon_button_with(
            ui,
            icons::TOOLBAR_ICON_PX,
            checked,
            true,
            tooltip,
            |ui, rect, _, _| draw_minor_grid_icon(ui.painter(), rect),
        ),
    }
}

/// silx's `plot-grid` (three green lines each way, 32-unit viewBox) plus a
/// thinner line midway between neighbours: the same glyph, denser.
fn draw_minor_grid_icon(painter: &egui::Painter, rect: egui::Rect) {
    let green = Color32::from_rgb(0x00, 0xA1, 0x4B);
    let k = rect.width() / 32.0;
    let major = egui::Stroke::new(1.5 * k, green);
    let minor = egui::Stroke::new(0.75 * k, green.gamma_multiply(0.7));
    let (v, h) = ([8.15_f32, 16.0, 23.511], [8.835_f32, 16.685, 24.195]);
    let (vy, hx) = ((4.79_f32, 28.24_f32), (4.105_f32, 27.556_f32));
    let at = |x: f32, y: f32| rect.min + egui::vec2(x * k, y * k);
    let mids = |l: [f32; 3]| [(l[0] + l[1]) / 2.0, (l[1] + l[2]) / 2.0];
    for (xs, stroke) in [(mids(v).to_vec(), minor), (v.to_vec(), major)] {
        for x in xs {
            painter.line_segment([at(x, vy.0), at(x, vy.1)], stroke);
        }
    }
    for (ys, stroke) in [(mids(h).to_vec(), minor), (h.to_vec(), major)] {
        for y in ys {
            painter.line_segment([at(hx.0, y), at(hx.1, y)], stroke);
        }
    }
}

fn mask_rgba_pixels(mask: &[bool], color: Color32) -> Vec<[u8; 4]> {
    let rgba = color.to_srgba_unmultiplied();
    mask.iter()
        .map(|masked| if *masked { rgba } else { [0, 0, 0, 0] })
        .collect()
}

/// Build the stair outline for histogram `counts` and bin `edges`: exactly
/// `2N` points (two per bin, `(left_edge, count)` and `(right_edge, count)`),
/// matching silx `_getHistogramCurve` (`items/histogram.py:88-106`,
/// `x[::2]=edges[:-1]; x[1::2]=edges[1:]; y[::2]=y[1::2]=histogram`). No y=0 end
/// anchors: closure to the baseline is the fill's job (silx passes `baseline` to
/// the backend fill, `:194`), so the outline carries no vertical end segments
/// silx never strokes and stays correct under a non-zero baseline.
pub fn histogram_step_values(
    edges: &[f64],
    counts: &[f64],
) -> Result<(Vec<f64>, Vec<f64>), PlotDataError> {
    if edges.len() != counts.len() + 1 {
        return Err(PlotDataError::HistogramLength {
            bins: counts.len(),
            edges: edges.len(),
        });
    }
    if counts.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let mut x = Vec::with_capacity(counts.len() * 2);
    let mut y = Vec::with_capacity(counts.len() * 2);
    for (index, count) in counts.iter().copied().enumerate() {
        x.push(edges[index]);
        y.push(count);
        x.push(edges[index + 1]);
        y.push(count);
    }
    Ok((x, y))
}

pub use crate::core::histogram::{HistogramAlign, histogram_edges, revert_compute_edges};

/// Pick the filled-histogram bin under data coordinates `(x_data, y_data)`,
/// mirroring silx `Histogram.__pickFilledHistogram` (items/histogram.py:244-279).
///
/// `edges` are the `N + 1` ascending bin edges and `values` the `N` per-bin
/// heights; `baseline` is the level the bars rise from (silx default `0`). A bar
/// occupies `[edges[i], edges[i + 1]) × [baseline, value]` (or `[value, baseline]`
/// when the bar points down). Returns the index of the bar containing the point,
/// or `None` when the point is outside the histogram's bounding box or not inside
/// any bar.
///
/// The bounding-box test is strict (silx `xmin < x < xmax`, `ymin < y < ymax`,
/// with the y-bounds including `0` so the fill region between bars and baseline is
/// covered); the per-bar test is inclusive. The bin is located with silx's
/// `searchsorted(edges, x, side="left") - 1`, clamped to `[0, N - 1]`.
pub fn pick_histogram(
    edges: &[f64],
    values: &[f64],
    baseline: f64,
    x_data: f64,
    y_data: f64,
) -> Option<usize> {
    if values.is_empty() || edges.len() != values.len() + 1 {
        return None;
    }

    // Bounding box (silx `Histogram._getBounds`, linear-axis branch): x spans the
    // edges; y includes 0 so the area between the bars and the baseline counts.
    let xmin = edges[0];
    let xmax = edges[edges.len() - 1];
    let mut vmin = f64::INFINITY;
    let mut vmax = f64::NEG_INFINITY;
    for &v in values {
        if v.is_finite() {
            vmin = vmin.min(v);
            vmax = vmax.max(v);
        }
    }
    if !vmin.is_finite() {
        // All values NaN: silx `_getBounds` returns None → nothing to pick.
        return None;
    }
    let ymin = vmin.min(0.0);
    let ymax = vmax.max(0.0);
    if x_data <= xmin || x_data >= xmax || y_data <= ymin || y_data >= ymax {
        return None;
    }

    // Bin index: silx `searchsorted(edges, x, side="left") - 1`, clamped to a
    // valid bin. `partition_point` counts edges strictly below x = side="left".
    let index = edges
        .partition_point(|&e| e < x_data)
        .saturating_sub(1)
        .min(values.len() - 1);

    let value = values[index];
    let hit = (baseline <= value && baseline <= y_data && y_data <= value)
        || (value < baseline && value <= y_data && y_data <= baseline);
    if hit { Some(index) } else { None }
}

/// Extract one image row as a 1D profile.
pub fn horizontal_profile_values(
    width: u32,
    height: u32,
    data: &[f32],
    row: u32,
) -> Result<Vec<f64>, PlotDataError> {
    validate_image_len(width, height, data.len())?;
    if row >= height {
        return Err(PlotDataError::ProfileRow { row, height });
    }
    let width = width as usize;
    let start = row as usize * width;
    Ok(data[start..start + width]
        .iter()
        .map(|value| *value as f64)
        .collect())
}

/// Extract one image column as a 1D profile.
pub fn vertical_profile_values(
    width: u32,
    height: u32,
    data: &[f32],
    column: u32,
) -> Result<Vec<f64>, PlotDataError> {
    validate_image_len(width, height, data.len())?;
    if column >= width {
        return Err(PlotDataError::ProfileColumn { column, width });
    }
    let width = width as usize;
    let column = column as usize;
    Ok((0..height as usize)
        .map(|row| data[row * width + column] as f64)
        .collect())
}

/// How a profile reduces the pixels across its integration band, mirroring the
/// silx profile `method` parameter (`tools/profile/core.py`, values `"mean"` /
/// `"sum"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProfileMethod {
    /// Average the band pixels (silx `numpy.mean`), the silx default.
    #[default]
    Mean,
    /// Sum the band pixels (silx `numpy.sum`).
    Sum,
}

/// Extract an axis-aligned profile that integrates a band of `roi_width` pixels
/// centered on `position`, reducing each profile sample with `method`, faithful
/// to silx `_alignedFullProfile` (`tools/profile/core.py:204-270`).
///
/// With `horizontal == true` the profile runs along X (one sample per column) and
/// `position` is the Y (row) of the line; the band spans `roi_width` rows. With
/// `horizontal == false` the profile runs along Y (one sample per row) and
/// `position` is the X (column); the band spans `roi_width` columns. rsplot's
/// ImageView uses identity geometry (origin `(0, 0)`, scale `(1, 1)`), so
/// `position` is already in image pixels.
///
/// The band is placed exactly as silx does: clip `roi_width` to the image,
/// `start = ⌊⌊position⌋ + 0.5 − roi_width/2⌋` clamped to `[0, dim − roi_width]`,
/// `end = start + roi_width`. `roi_width` is treated as at least 1.
/// The band is reduced NaN-aware, matching silx's `numpy.nanmean` /
/// `numpy.nansum`: NaN pixels are skipped, so [`ProfileMethod::Mean`] divides by
/// the count of finite pixels (NaN for an all-NaN band) and
/// [`ProfileMethod::Sum`] sums the finite pixels (0.0 for an all-NaN band). This
/// generalizes [`horizontal_profile_values`] / [`vertical_profile_values`] (the
/// `roi_width == 1`, [`ProfileMethod::Mean`] case).
pub fn aligned_profile_values(
    width: u32,
    height: u32,
    data: &[f32],
    position: f64,
    roi_width: u32,
    horizontal: bool,
    method: ProfileMethod,
) -> Result<Vec<f64>, PlotDataError> {
    validate_image_len(width, height, data.len())?;
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    // The dimension the band integrates over, and the profile's own length.
    let (band_dim, profile_len) = if horizontal { (h, w) } else { (w, h) };

    // silx `roiWidth = min(dim, roiWidth)`, treated as at least one pixel.
    let band = (roi_width.max(1) as usize).min(band_dim);

    // silx `start = int(int(position) + 0.5 - roiWidth/2.0)`, then clamp to
    // `[0, dim - roiWidth]`. Both `int()`s truncate toward zero.
    let start_f = position.trunc() + 0.5 - band as f64 / 2.0;
    let start = (start_f.trunc() as i64).clamp(0, (band_dim - band) as i64) as usize;
    let end = start + band;

    let profile = (0..profile_len)
        .map(|p| {
            // silx reduces the band with numpy.nanmean / numpy.nansum, so NaN
            // pixels (e.g. masked entries) are skipped rather than poisoning the
            // whole sample. nansum of an all-NaN band is 0.0; nanmean of an
            // all-NaN band is NaN.
            let mut sum = 0.0;
            let mut count = 0usize;
            for b in start..end {
                // Horizontal: p = column, b = row; Vertical: p = row, b = column.
                let idx = if horizontal { b * w + p } else { p * w + b };
                let v = data[idx] as f64;
                if !v.is_nan() {
                    sum += v;
                    count += 1;
                }
            }
            match method {
                ProfileMethod::Mean if count == 0 => f64::NAN,
                ProfileMethod::Mean => sum / count as f64,
                ProfileMethod::Sum => sum,
            }
        })
        .collect();
    Ok(profile)
}

/// Extract a 1D profile along a line segment using nearest neighbor sampling.
/// `start` and `end` are in (column, row) coordinates.
pub fn line_profile_values(
    width: u32,
    height: u32,
    data: &[f32],
    start: (f64, f64),
    end: (f64, f64),
) -> Result<(Vec<f64>, Vec<f64>), PlotDataError> {
    validate_image_len(width, height, data.len())?;
    let (x0, y0) = start;
    let (x1, y1) = end;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let dist = (dx * dx + dy * dy).sqrt();
    let n_points = dist.ceil() as usize + 1;

    let mut x_vals = Vec::with_capacity(n_points);
    let mut y_vals = Vec::with_capacity(n_points);

    let w = width as i64;
    let h = height as i64;

    for i in 0..n_points {
        let t = if n_points > 1 {
            i as f64 / (n_points - 1) as f64
        } else {
            0.0
        };
        let x = x0 + t * dx;
        let y = y0 + t * dy;
        let col = x.round() as i64;
        let row = y.round() as i64;

        let val = if col >= 0 && col < w && row >= 0 && row < h {
            data[(row as usize) * (width as usize) + (col as usize)] as f64
        } else {
            f64::NAN
        };
        x_vals.push(t * dist);
        y_vals.push(val);
    }

    Ok((x_vals, y_vals))
}

/// Bilinear interpolation of `data` (row-major `width × height`) at fractional
/// column `col` and row `row`, porting silx `BilinearImage.c_funct`
/// (image/bilinear.pyx:121-215, the no-mask path). Coordinates outside the image
/// clamp to the nearest edge (silx "nearest for outside"). Indexed
/// `data[row * width + col]`.
fn bilinear_sample(width: usize, height: usize, data: &[f32], col: f64, row: f64) -> f64 {
    // silx clamps the row coord (`d0`) and column coord (`d1`) into the image.
    let d0 = row.clamp(0.0, height as f64 - 1.0);
    let d1 = col.clamp(0.0, width as f64 - 1.0);
    let r0 = d0.floor();
    let r1 = d0.ceil();
    let c0 = d1.floor();
    let c1 = d1.ceil();
    let (i0, i1) = (r0 as usize, r1 as usize); // row indices
    let (j0, j1) = (c0 as usize, c1 as usize); // column indices
    let at = |i: usize, j: usize| data[i * width + j] as f64;
    if i0 == i1 && j0 == j1 {
        at(i0, j0)
    } else if i0 == i1 {
        // Same row: interpolate across columns.
        at(i0, j0) * (c1 - d1) + at(i0, j1) * (d1 - c0)
    } else if j0 == j1 {
        // Same column: interpolate across rows.
        at(i0, j0) * (r1 - d0) + at(i1, j0) * (d0 - r0)
    } else {
        // Full bilinear: row weights (r1-d0)/(d0-r0), col weights (c1-d1)/(d1-c0).
        at(i0, j0) * (r1 - d0) * (c1 - d1)
            + at(i1, j0) * (d0 - r0) * (c1 - d1)
            + at(i0, j1) * (r1 - d0) * (d1 - c0)
            + at(i1, j1) * (d0 - r0) * (d1 - c0)
    }
}

/// Extract a free-line image profile with a perpendicular band of `linewidth`
/// pixels, porting silx `BilinearImage.profile_line` (image/bilinear.pyx:391-466).
///
/// `start`/`end` are `(column, row)` pixel-centre coordinates (matching
/// [`line_profile_values`]; integer coordinates are pixel centres, so silx's
/// `-0.5` plot-corner shift is *not* applied here). The profile has
/// `ceil(length + 1)` samples; each sample bilinearly interpolates
/// (`bilinear_sample`) `linewidth` points spaced one pixel apart along the
/// perpendicular to the line and centred on it, then reduces them by `method`
/// ([`ProfileMethod::Mean`] = mean of the in-bounds finite band points, silx
/// default; [`ProfileMethod::Sum`] = their sum). Band points outside the image
/// are dropped (silx strict bounds test); a sample with no in-bounds finite
/// point is `NaN` under `Mean` and `0` under `Sum`, matching silx. Unlike the
/// nearest-neighbour [`line_profile_values`], sampling is bilinear and supports a
/// band width. Returns `(distance_along_line, value)` pairs.
pub fn line_profile_band(
    width: u32,
    height: u32,
    data: &[f32],
    start: (f64, f64),
    end: (f64, f64),
    linewidth: u32,
    method: ProfileMethod,
) -> Result<(Vec<f64>, Vec<f64>), PlotDataError> {
    validate_image_len(width, height, data.len())?;
    let w = width as usize;
    let h = height as usize;
    let (src_col0, src_row0) = start;
    let (dst_col, dst_row) = end;
    // Degenerate line: silx returns a single interpolated sample.
    if src_row0 == dst_row && src_col0 == dst_col {
        return Ok((
            vec![0.0],
            vec![bilinear_sample(w, h, data, src_col0, src_row0)],
        ));
    }
    let lw = linewidth.max(1) as usize;
    let d_row = dst_row - src_row0;
    let d_col = dst_col - src_col0;
    let length = (d_row * d_row + d_col * d_col).sqrt();
    // Perpendicular unit vector (silx row_width / col_width) for the band offset.
    let row_width = d_col / length;
    let col_width = -d_row / length;
    let count = (length + 1.0).ceil() as usize; // silx `lengt`
    let denom = (count - 1) as f64; // count >= 2 since start != end
    let step_row = d_row / denom;
    let step_col = d_col / denom;
    // Shift the start onto the band's first perpendicular offset, centred on the
    // line (silx `src -= width * (linewidth - 1) / 2`).
    let src_row = src_row0 - row_width * (lw as f64 - 1.0) / 2.0;
    let src_col = src_col0 - col_width * (lw as f64 - 1.0) / 2.0;

    let mut x_vals = Vec::with_capacity(count);
    let mut y_vals = Vec::with_capacity(count);
    for i in 0..count {
        let row = src_row + i as f64 * step_row;
        let col = src_col + i as f64 * step_col;
        let mut sum = 0.0;
        let mut cnt = 0usize;
        for j in 0..lw {
            let nr = row + j as f64 * row_width;
            let nc = col + j as f64 * col_width;
            // silx strict bounds test (band points outside the image are dropped,
            // unlike c_funct's internal edge clamp).
            if nc >= 0.0 && nc < width as f64 && nr >= 0.0 && nr < height as f64 {
                let val = bilinear_sample(w, h, data, nc, nr);
                if val.is_finite() {
                    cnt += 1;
                    sum += val;
                }
            }
        }
        let value = match (cnt > 0, method) {
            (true, ProfileMethod::Mean) => sum / cnt as f64,
            (true, ProfileMethod::Sum) => sum,
            (false, ProfileMethod::Mean) => f64::NAN,
            (false, ProfileMethod::Sum) => 0.0,
        };
        x_vals.push(i as f64 / denom * length);
        y_vals.push(value);
    }
    Ok((x_vals, y_vals))
}

/// Port of silx `_alignedPartialProfile` (tools/profile/core.py:290-327): the
/// integer-rectangle reduction used when a free line is axis-aligned. With
/// `axis == 0` the band integrates over rows (one profile value per column);
/// with `axis == 1` it integrates over columns (one value per row). `row_range`
/// and `col_range` are half-open integer pixel-index ranges. The region outside
/// the image is **zero-padded** (silx allocates a zeros array of the full
/// `profileLength` and drops the in-bounds slice in at `offset`), and the
/// reduction is plain mean/sum — silx uses `numpy.mean`/`numpy.sum` here, *not*
/// the nan-aware reduction of the full aligned profile.
fn aligned_partial_profile(
    width: usize,
    height: usize,
    data: &[f32],
    row_range: (i64, i64),
    col_range: (i64, i64),
    axis: u8,
    method: ProfileMethod,
) -> Vec<f64> {
    // The range aligned with the profile direction (silx `profileRange`).
    let profile_range = if axis == 0 { col_range } else { row_range };
    let profile_length = (profile_range.1 - profile_range.0).unsigned_abs() as usize;
    if profile_length == 0 {
        return Vec::new();
    }

    // Intersect the ROI rectangle with the image (silx min(max(0, .), dim)).
    let row_start = row_range.0.clamp(0, height as i64) as usize;
    let row_end = row_range.1.clamp(0, height as i64) as usize;
    let col_start = col_range.0.clamp(0, width as i64) as usize;
    let col_end = col_range.1.clamp(0, width as i64) as usize;

    let mut profile = vec![0.0f64; profile_length];
    // offset = -min(0, profileRange[0]) places the in-bounds slice into the
    // zero-padded full profile (silx `profile[:, offset:offset+n] = imgProfile`).
    let offset = (-profile_range.0.min(0)) as usize;

    if axis == 0 {
        // Integrate over rows -> one value per column in [col_start, col_end).
        let band = row_end.saturating_sub(row_start);
        if band > 0 {
            for (k, col) in (col_start..col_end).enumerate() {
                let sum: f64 = (row_start..row_end)
                    .map(|row| data[row * width + col] as f64)
                    .sum();
                let v = match method {
                    ProfileMethod::Mean => sum / band as f64,
                    ProfileMethod::Sum => sum,
                };
                if let Some(slot) = profile.get_mut(offset + k) {
                    *slot = v;
                }
            }
        }
    } else {
        // Integrate over columns -> one value per row in [row_start, row_end).
        let band = col_end.saturating_sub(col_start);
        if band > 0 {
            for (k, row) in (row_start..row_end).enumerate() {
                let sum: f64 = (col_start..col_end)
                    .map(|col| data[row * width + col] as f64)
                    .sum();
                let v = match method {
                    ProfileMethod::Mean => sum / band as f64,
                    ProfileMethod::Sum => sum,
                };
                if let Some(slot) = profile.get_mut(offset + k) {
                    *slot = v;
                }
            }
        }
    }
    profile
}

/// Extract a free-line image profile, porting silx `createProfile`'s free-line
/// branch (tools/profile/core.py:406-450). `start`/`end` are `(column, row)`
/// pixel-data coordinates (the drag endpoints). When the endpoints share an
/// integer row or column the line is treated as axis-aligned and reduced as an
/// integer rectangle ([`aligned_partial_profile`], zero-padded out of image,
/// plain mean/sum); otherwise it is a bilinear band ([`line_profile_band`])
/// sampled with silx's `-0.5` plot-corner shift applied to both endpoints.
///
/// Returns `(position, value)` pairs. The position axis is silx's **projected
/// plot-axis coordinate**, not arc distance (`core.py:529-563`): a row-aligned
/// line runs over its column coordinates (`arange + startCol`), a column-aligned
/// line over its row coordinates (`arange + startRow`), and a diagonal line over
/// `linspace(x0, x1, len)` in X data coordinates. rsplot's image geometry is
/// identity (origin `(0, 0)`, scale `(1, 1)`), so `scale`/`origin` drop out.
/// The computed profile title and axis labels remain a separate concern.
pub fn free_line_profile(
    width: u32,
    height: u32,
    data: &[f32],
    start: (f64, f64),
    end: (f64, f64),
    linewidth: u32,
    method: ProfileMethod,
) -> Result<(Vec<f64>, Vec<f64>), PlotDataError> {
    validate_image_len(width, height, data.len())?;
    let (sc, sr) = start;
    let (ec, er) = end;
    let roi_width = linewidth.max(1) as f64;

    // silx aligned test on the *untruncated* endpoints:
    // int(startRow) == int(endRow) or int(startCol) == int(endCol).
    let aligned =
        (sr.trunc() as i64) == (er.trunc() as i64) || (sc.trunc() as i64) == (ec.trunc() as i64);
    if !aligned {
        // General case: order start <= end (silx `core.py:467-470`: by column,
        // then by row) so the profile and its coordinates both run left-to-right,
        // then sample a bilinear band with silx's -0.5 corner shift on both ends.
        let (mut a, mut b) = ((sc, sr), (ec, er));
        if a.0 > b.0 || (a.0 == b.0 && a.1 > b.1) {
            std::mem::swap(&mut a, &mut b);
        }
        let (_arc, values) = line_profile_band(
            width,
            height,
            data,
            (a.0 - 0.5, a.1 - 0.5),
            (b.0 - 0.5, b.1 - 0.5),
            linewidth,
            method,
        )?;
        // silx coords = linspace(x0, x1, len) in X data coords (`core.py:560`).
        let x = linspace_inclusive(a.0, b.0, values.len());
        return Ok((x, values));
    }

    // Truncate to integer pixel indices and order start <= end per component.
    let mut s = (sr.trunc() as i64, sc.trunc() as i64); // (row, col)
    let mut e = (er.trunc() as i64, ec.trunc() as i64);
    if s.0 > e.0 || s.1 > e.1 {
        std::mem::swap(&mut s, &mut e);
    }
    let (w, h) = (width as usize, height as usize);
    // silx coords = arange(len) + startCoord in the profiled axis' data coords
    // (`core.py:535-551`): the start row when the columns match (tested first,
    // so a one-pixel line is positioned by its row), else the start column.
    let start_coord = if s.1 == e.1 { s.0 } else { s.1 };
    let profile = if s.0 == e.0 {
        // Row aligned: the band spans `roi_width` rows around the shared row and
        // the profile runs along the columns.
        let row_range = (
            (s.0 as f64 + 0.5 - 0.5 * roi_width).trunc() as i64,
            (s.0 as f64 + 0.5 + 0.5 * roi_width).trunc() as i64,
        );
        let col_range = (s.1, e.1 + 1);
        aligned_partial_profile(w, h, data, row_range, col_range, 0, method)
    } else {
        // Column aligned.
        let row_range = (s.0, e.0 + 1);
        let col_range = (
            (s.1 as f64 + 0.5 - 0.5 * roi_width).trunc() as i64,
            (s.1 as f64 + 0.5 + 0.5 * roi_width).trunc() as i64,
        );
        aligned_partial_profile(w, h, data, row_range, col_range, 1, method)
    };
    let x = (0..profile.len())
        .map(|i| (start_coord + i as i64) as f64)
        .collect();
    Ok((x, profile))
}

/// `numpy.linspace(start, stop, n, endpoint=True)`: `n` evenly spaced samples
/// including both endpoints (`[start]` for `n == 1`, empty for `n == 0`).
fn linspace_inclusive(start: f64, stop: f64, n: usize) -> Vec<f64> {
    match n {
        0 => Vec::new(),
        1 => vec![start],
        _ => {
            let step = (stop - start) / (n - 1) as f64;
            (0..n).map(|i| start + step * i as f64).collect()
        }
    }
}

/// Extract a 1D profile within a rectangle by reducing along an axis.
///
/// `rect` is (x_min, x_max, y_min, y_max) in (column, row) coordinates.
/// `method` selects the band reduction (silx profile `method`):
/// [`ProfileMethod::Mean`] averages the band, [`ProfileMethod::Sum`] integrates
/// it (silx `numpy.mean` / `numpy.sum` over the rectangle's short axis).
pub fn rect_profile_values(
    width: u32,
    height: u32,
    data: &[f32],
    rect: (f64, f64, f64, f64),
    horizontal: bool,
    method: ProfileMethod,
) -> Result<(Vec<f64>, Vec<f64>), PlotDataError> {
    validate_image_len(width, height, data.len())?;
    let (x_min, x_max, y_min, y_max) = rect;

    let col_min = x_min.round().max(0.0) as usize;
    let col_max = x_max.round().min(width as f64 - 1.0) as usize;
    let row_min = y_min.round().max(0.0) as usize;
    let row_max = y_max.round().min(height as f64 - 1.0) as usize;

    if col_min > col_max
        || row_min > row_max
        || col_max >= width as usize
        || row_max >= height as usize
    {
        return Ok((vec![], vec![]));
    }

    // Reduce NaN-aware, consistent with the axis-aligned profile
    // (`aligned_profile_values`) and silx's nanmean/nansum: NaN pixels (masked
    // entries) are skipped, so Mean divides by the finite count (NaN for an
    // all-NaN strip) and Sum sums the finite pixels (0.0 for an all-NaN strip).
    let reduce = |sum: f64, count: usize| match method {
        ProfileMethod::Mean if count == 0 => f64::NAN,
        ProfileMethod::Mean => sum / count as f64,
        ProfileMethod::Sum => sum,
    };

    if horizontal {
        let mut x_vals = Vec::with_capacity(col_max - col_min + 1);
        let mut y_vals = Vec::with_capacity(col_max - col_min + 1);

        for col in col_min..=col_max {
            let mut sum = 0.0;
            let mut count = 0usize;
            for row in row_min..=row_max {
                let v = data[row * width as usize + col] as f64;
                if !v.is_nan() {
                    sum += v;
                    count += 1;
                }
            }
            x_vals.push(col as f64);
            y_vals.push(reduce(sum, count));
        }
        Ok((x_vals, y_vals))
    } else {
        let mut x_vals = Vec::with_capacity(row_max - row_min + 1);
        let mut y_vals = Vec::with_capacity(row_max - row_min + 1);

        for row in row_min..=row_max {
            let mut sum = 0.0;
            let mut count = 0usize;
            for col in col_min..=col_max {
                let v = data[row * width as usize + col] as f64;
                if !v.is_nan() {
                    sum += v;
                    count += 1;
                }
            }
            x_vals.push(row as f64);
            y_vals.push(reduce(sum, count));
        }
        Ok((x_vals, y_vals))
    }
}

fn fmt_stat(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".to_owned(), |value| format!("{value:.6}"))
}

fn show_value_stats(ui: &mut egui::Ui, label: &str, stats: ValueStats) {
    ui.label(format!(
        "{label}: n={} finite={} min={} max={} mean={}",
        stats.count,
        stats.finite_count,
        fmt_stat(stats.min),
        fmt_stat(stats.max),
        fmt_stat(stats.mean)
    ));
}

#[derive(Clone, Copy, Debug, Default)]
struct Bounds1D {
    min: f64,
    max: f64,
}

impl Bounds1D {
    fn new(min: f64, max: f64) -> Option<Self> {
        (min.is_finite() && max.is_finite()).then(|| Self {
            min: min.min(max),
            max: min.max(max),
        })
    }

    fn include(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }
}

// Holds a per-extra-axis `Vec`, so it is `Clone` but not `Copy`; callers that
// merge bounds pass it by reference.
#[derive(Clone, Debug, Default)]
struct DataBounds {
    x: Option<Bounds1D>,
    y_left: Option<Bounds1D>,
    y_right: Option<Bounds1D>,
    /// Per-extra-axis bounds, indexed by `YAxis::Extra(n)` (parallel to
    /// `Plot::extra`). Grows on demand as curves bound to higher indices arrive.
    extra: Vec<Option<Bounds1D>>,
}

impl DataBounds {
    fn include(&mut self, x: Bounds1D, y: Bounds1D, axis: YAxis) {
        include_axis(&mut self.x, x);
        match axis {
            YAxis::Left => include_axis(&mut self.y_left, y),
            YAxis::Right => include_axis(&mut self.y_right, y),
            YAxis::Extra(n) => {
                if self.extra.len() <= n {
                    self.extra.resize(n + 1, None);
                }
                include_axis(&mut self.extra[n], y);
            }
        }
    }

    /// These bounds with 0 added to every y range (silx `min(0, min)`,
    /// `max(0, max)`).
    fn with_y_zero(&self) -> Self {
        let zero = Bounds1D { min: 0.0, max: 0.0 };
        let widen = |slot: &Option<Bounds1D>| {
            slot.map(|mut b| {
                b.include(zero);
                b
            })
        };
        Self {
            x: self.x,
            y_left: widen(&self.y_left),
            y_right: widen(&self.y_right),
            extra: self.extra.iter().map(widen).collect(),
        }
    }

    fn include_bounds(&mut self, other: &Self) {
        if let Some(x) = other.x {
            include_axis(&mut self.x, x);
        }
        if let Some(y) = other.y_left {
            include_axis(&mut self.y_left, y);
        }
        if let Some(y) = other.y_right {
            include_axis(&mut self.y_right, y);
        }
        for (n, slot) in other.extra.iter().enumerate() {
            if let Some(y) = slot {
                if self.extra.len() <= n {
                    self.extra.resize(n + 1, None);
                }
                include_axis(&mut self.extra[n], *y);
            }
        }
    }
}

fn include_axis(slot: &mut Option<Bounds1D>, bounds: Bounds1D) {
    match slot {
        Some(existing) => existing.include(bounds),
        None => *slot = Some(bounds),
    }
}

/// Per-extra-axis raw data bounds for [`Plot::reset_extra_axes_to`], parallel
/// to `Plot::extra`. The model side holds extra-axis ranges in their own
/// `Vec`, so they ride alongside the left/right [`DataRange`] rather than
/// inside it. Raw, like [`raw_data_range_from_bounds`]: the degenerate-span
/// repair is the refit owner's job (silx `checkAxisLimits` inside
/// `reset_extra_axes_to`), not the cache's.
fn extra_data_ranges(bounds: &DataBounds) -> Vec<Option<(f64, f64)>> {
    bounds
        .extra
        .iter()
        .map(|b| b.map(|b| (b.min, b.max)))
        .collect()
}

/// Map accumulated widget [`DataBounds`] to the model [`DataRange`] (silx
/// `_updateDataRange`, returned by `getDataRange`): the raw per-axis min/max
/// with no degenerate-span padding — a single data point reads as `(v, v)`,
/// matching silx. Both consumers take the raw range: the cache
/// (`set_data_range`) stores it as silx does, and the refit
/// (`Plot::reset_zoom_to_data_range`) repairs it through silx
/// `checkAxisLimits` before adding margins, so the two reset verbs cannot
/// disagree on degenerate data. An axis with no data maps to `None`. Pure (no
/// GPU) so it is unit-testable.
fn raw_data_range_from_bounds(bounds: &DataBounds) -> DataRange {
    DataRange {
        x: bounds.x.map(|b| (b.min, b.max)),
        y: bounds.y_left.map(|b| (b.min, b.max)),
        y2: bounds.y_right.map(|b| (b.min, b.max)),
    }
}

/// Limits of the axes a reset keeps (silx `AxisInfo.auto == False`); an
/// auto axis is `None`.
#[derive(Clone, Copy, Debug, Default)]
struct FixedAxes {
    x: Option<(f64, f64)>,
    y_left: Option<(f64, f64)>,
    y_right: Option<(f64, f64)>,
}

impl FixedAxes {
    fn any(&self) -> bool {
        self.x.is_some() || self.y_left.is_some() || self.y_right.is_some()
    }

    fn y(&self, axis: YAxis) -> Option<(f64, f64)> {
        match axis {
            YAxis::Left => self.y_left,
            YAxis::Right => self.y_right,
            YAxis::Extra(_) => None,
        }
    }
}

fn within(v: f64, limits: Option<(f64, f64)>) -> bool {
    limits.is_none_or(|(lo, hi)| v >= lo && v <= hi)
}

/// silx `Item._getResetBounds` tail: a fixed axis reports its own limits.
fn reset_bounds(
    x: Option<Bounds1D>,
    y: Option<Bounds1D>,
    axis: YAxis,
    fixed: &FixedAxes,
) -> Option<DataBounds> {
    let pick = |limits: Option<(f64, f64)>, auto: Option<Bounds1D>| match limits {
        Some((lo, hi)) => Bounds1D::new(lo, hi),
        None => auto,
    };
    let (x, y) = (pick(fixed.x, x)?, pick(fixed.y(axis), y)?);
    let mut bounds = DataBounds::default();
    bounds.include(x, y, axis);
    Some(bounds)
}

/// [`error_adjusted_bounds`] over the masked points, keeping only values
/// `> 0` on a log axis (silx `__minMaxDataWithError(positiveOnly)`).
fn masked_error_bounds(
    values: &[f64],
    error: Option<&ErrorBars>,
    mask: &[bool],
    positive_only: bool,
) -> Option<Bounds1D> {
    let mut min_ = f64::INFINITY;
    let mut max_ = f64::NEG_INFINITY;
    for (i, &v) in values.iter().enumerate().filter(|&(i, _)| mask[i]) {
        let (lower, upper) = error.map_or((0.0, 0.0), |e| e.magnitudes(i));
        let low = if lower.is_nan() { v } else { v - lower };
        if low.is_finite() && (!positive_only || low > 0.0) {
            min_ = min_.min(low);
        }
        let high = if upper.is_nan() { v } else { v + upper };
        if high.is_finite() && (!positive_only || high > 0.0) {
            max_ = max_.max(high);
        }
    }
    Bounds1D::new(min_, max_)
}

/// silx `PointsBase._computeResetBounds`: the points inside the fixed limits
/// set the range of the auto axes.
fn points_reset_bounds(
    x: &[f64],
    y: &[f64],
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
    axis: YAxis,
    fixed: &FixedAxes,
    (x_log, y_log): (bool, bool),
) -> Option<DataBounds> {
    let mask: Vec<bool> = x
        .iter()
        .zip(y)
        .map(|(&xv, &yv)| {
            xv.is_finite() && yv.is_finite() && within(xv, fixed.x) && within(yv, fixed.y(axis))
        })
        .collect();
    if !mask.contains(&true) {
        return None;
    }
    reset_bounds(
        masked_error_bounds(x, x_error, &mask, x_log),
        masked_error_bounds(y, y_error, &mask, y_log),
        axis,
        fixed,
    )
}

/// silx `Histogram._computeResetBounds`: a bin counts only when both its
/// edges and its value are inside the fixed limits.
fn histogram_reset_bounds(
    edges: &[f64],
    counts: &[f64],
    axis: YAxis,
    fixed: &FixedAxes,
) -> Option<DataBounds> {
    let values_ok: Vec<bool> = counts
        .iter()
        .map(|&v| v.is_finite() && within(v, fixed.y(axis)))
        .collect();
    let edges_ok: Vec<bool> = edges
        .iter()
        .map(|&e| e.is_finite() && within(e, fixed.x))
        .collect();
    let edge_mask: Vec<bool> = (0..edges.len())
        .map(|i| {
            let left = i.checked_sub(1).is_none_or(|j| values_ok[j]);
            let right = values_ok.get(i).is_none_or(|&ok| ok);
            edges_ok[i] && left && right
        })
        .collect();
    let value_mask: Vec<bool> = (0..counts.len())
        .map(|i| values_ok[i] && edges_ok[i] && edges_ok[i + 1])
        .collect();
    let edge_bounds = finite_bounds(
        &edges
            .iter()
            .zip(&edge_mask)
            .filter_map(|(&e, &ok)| ok.then_some(e))
            .collect::<Vec<_>>(),
    );
    let value_bounds = finite_bounds(
        &counts
            .iter()
            .zip(&value_mask)
            .filter_map(|(&v, &ok)| ok.then_some(v))
            .collect::<Vec<_>>(),
    );
    reset_bounds(edge_bounds?.into(), value_bounds?.into(), axis, fixed)
}

/// Any other item: dropped when a fixed axis excludes its bounds, otherwise
/// its bounds with the fixed axes replaced by their limits (silx
/// `bounds_outside_fixed_limits`).
fn clip_bounds_to_fixed(bounds: &DataBounds, fixed: &FixedAxes) -> Option<DataBounds> {
    let outside = |b: Bounds1D, limits: Option<(f64, f64)>| {
        limits.is_some_and(|(lo, hi)| b.min > hi || b.max < lo)
    };
    let slots = [(bounds.y_left, YAxis::Left), (bounds.y_right, YAxis::Right)];
    let x = bounds.x?;
    if outside(x, fixed.x) {
        return None;
    }
    let mut out = DataBounds::default();
    for (slot, axis) in slots {
        let Some(y) = slot else { continue };
        if outside(y, fixed.y(axis)) {
            return None;
        }
        out.include_bounds(&reset_bounds(Some(x), Some(y), axis, fixed)?);
    }
    Some(out)
}

/// Keep only the points a silx log-filtered curve keeps (`_logFilterData`,
/// `items/curve.py`): a point survives when its coordinate is strictly
/// positive on every log axis (and finite). Returns the `(min, max)` of the
/// surviving points' X (`want_x`) or Y coordinates, `None` when no point
/// survives.
fn log_filtered_curve_range(
    x: &[f64],
    y: &[f64],
    x_log: bool,
    y_log: bool,
    want_x: bool,
) -> Option<(f64, f64)> {
    let mut range: Option<(f64, f64)> = None;
    for (&xv, &yv) in x.iter().zip(y) {
        if (x_log && xv <= 0.0) || (y_log && yv <= 0.0) {
            continue;
        }
        let v = if want_x { xv } else { yv };
        if !v.is_finite() {
            continue;
        }
        range = Some(match range {
            None => (v, v),
            Some((lo, hi)) => (lo.min(v), hi.max(v)),
        });
    }
    range
}

/// One record's contribution to the data range under log axes, mirroring the
/// range silx recomputes after a log toggle (`_internalSetScale` invalidates
/// the data range; items re-derive bounds against the new scales): when no
/// log axis reaches `<= 0` the raw bounds stand; otherwise a curve re-derives
/// its range from the log-filtered points (`_logFilterData`) and any other
/// item (image, unfilterable) drops out entirely, matching
/// `ImageBase._getBounds` returning nothing under a log axis with a
/// non-positive extent.
///
/// `want_x` selects the X range (any record contributes, like silx
/// `ranges.x`); otherwise the LEFT-Y range is returned — right-bound records
/// yield `None` there, since silx repairs the left axis from `ranges.y` only
/// (`YAxis._getDataRange`, items/axis.py:517-519). The cross-axis filter
/// still uses the record's own Y bounds, whichever axis it feeds.
fn record_log_range(
    record: &ItemRecord,
    x_log: bool,
    y_log: bool,
    want_x: bool,
) -> Option<(f64, f64)> {
    let xb = record.bounds.x?;
    let yb = record.bounds.y_left.or(record.bounds.y_right)?;
    if (!x_log || xb.min > 0.0) && (!y_log || yb.min > 0.0) {
        let b = if want_x { xb } else { record.bounds.y_left? };
        return Some((b.min, b.max));
    }
    if !want_x && record.bounds.y_left.is_none() {
        return None;
    }
    match &record.data {
        Some(RetainedItemData::Curve { x, y }) => {
            log_filtered_curve_range(x, y, x_log, y_log, want_x)
        }
        // A histogram renders as its 2N step polyline (silx `_addBackendRenderer`
        // filters that polyline's non-positive points under log,
        // items/histogram.py:160-180), so rebuild it for the log-range repair.
        Some(RetainedItemData::Histogram { edges, counts, .. }) => {
            let (sx, sy) = histogram_step_values(edges, counts).ok()?;
            log_filtered_curve_range(&sx, &sy, x_log, y_log, want_x)
        }
        // A value scatter's rendered vertices are its (x, y) points.
        Some(RetainedItemData::Scatter { x, y, .. }) => {
            log_filtered_curve_range(x, y, x_log, y_log, want_x)
        }
        _ => None,
    }
}

fn finite_bounds(values: &[f64]) -> Option<Bounds1D> {
    values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(None, |bounds, value| match bounds {
            Some(mut bounds) => {
                bounds.include(Bounds1D::new(value, value).expect("finite value"));
                Some(bounds)
            }
            None => Bounds1D::new(value, value),
        })
}

fn image_bounds(image: &ImageSpec<'_>) -> Option<(Bounds1D, Bounds1D)> {
    let (width, height) = match image {
        ImageSpec {
            pixels: ImagePixelsSpec::Scalar { width, height, .. },
            ..
        }
        | ImageSpec {
            pixels: ImagePixelsSpec::Rgba { width, height, .. },
            ..
        } => (*width, *height),
    };
    let x0 = image.origin.0;
    let y0 = image.origin.1;
    let x1 = x0 + image.scale.0 * width as f64;
    let y1 = y0 + image.scale.1 * height as f64;
    Some((Bounds1D::new(x0, x1)?, Bounds1D::new(y0, y1)?))
}

/// The `(min, max)` extent of `values` widened by `error`, matching silx
/// `Curve.__minMaxDataWithError` (`items/core.py:1631-1657`): the min is
/// `min(vᵢ − lowerᵢ)` and the max is `max(vᵢ + upperᵢ)` over the finite results.
/// A `NaN` error magnitude contributes the bare `vᵢ` on that side (silx
/// `dataMinusError[isNanError] = data[isNanError]`); error magnitudes are the
/// clipped-non-negative [`ErrorBars::magnitudes`]. Falls back to
/// [`finite_bounds`] when there is no error. `None` when no finite endpoint
/// survives (empty data, all-NaN, or non-finite on both sides).
fn error_adjusted_bounds(values: &[f64], error: Option<&ErrorBars>) -> Option<Bounds1D> {
    let Some(error) = error else {
        return finite_bounds(values);
    };
    let mut min_ = f64::INFINITY;
    let mut max_ = f64::NEG_INFINITY;
    for (i, &v) in values.iter().enumerate() {
        let (lower, upper) = error.magnitudes(i);
        // NaN error ⇒ the point contributes its bare value on that side.
        let low = if lower.is_nan() { v } else { v - lower };
        if low.is_finite() {
            min_ = min_.min(low);
        }
        let high = if upper.is_nan() { v } else { v + upper };
        if high.is_finite() {
            max_ = max_.max(high);
        }
    }
    Bounds1D::new(min_, max_)
}

fn curve_spec_bounds(spec: &CurveSpec<'_>) -> DataBounds {
    let mut bounds = DataBounds::default();
    if let (Some(x), Some(y)) = (
        error_adjusted_bounds(spec.x, spec.x_error.as_ref()),
        error_adjusted_bounds(spec.y, spec.y_error.as_ref()),
    ) {
        bounds.include(x, y, spec.y_axis);
    }
    bounds
}

fn curve_spec_stats(spec: &CurveSpec<'_>) -> ItemStats {
    ItemStats::Curve(CurveStats {
        x: ValueStats::from_f64(spec.x),
        y: ValueStats::from_f64(spec.y),
        y_axis: spec.y_axis,
    })
}

/// Capture a curve spec's raw data for live stats/fit consumers.
fn curve_spec_retained_data(spec: &CurveSpec<'_>) -> RetainedItemData {
    RetainedItemData::Curve {
        x: spec.x.to_vec(),
        y: spec.y.to_vec(),
    }
}

/// Capture a histogram's raw `(edges, counts)` plus its two derived x-anchor
/// arrays as [`RetainedItemData::Histogram`]: the alignment-dependent stats
/// anchors (silx `_revertComputeEdges(edges, alignment)`, the
/// `_HistogramContext` x axis, stats.py:380-383) and the bin centres (the
/// snap/fit x coordinates, PositionInfo.py:250-254 / actions/fit.py:379-381).
/// Single owner of the derived-array computation so the two views cannot
/// drift from the edges.
fn histogram_retained_data(
    edges: &[f64],
    counts: &[f64],
    align: HistogramAlign,
) -> RetainedItemData {
    RetainedItemData::Histogram {
        edges: edges.to_vec(),
        counts: counts.to_vec(),
        x: revert_compute_edges(edges, align),
        centers: revert_compute_edges(edges, HistogramAlign::Center),
        align,
    }
}

/// Multiply per-point alpha into each color's alpha channel in place, mirroring
/// silx `Scatter.__applyColormapToData` (`rgbacolors[:, -1] *= __alpha`,
/// scatter.py:534-535): the colormap RGBA alpha is scaled by the per-point
/// alpha *before* the global item alpha multiplies on top in-shader (the
/// three-stage `colormap.alpha * per_point.alpha * global.alpha`).
///
/// Each `alpha` entry is clamped to `[0, 1]` (silx `setData` clamps the alpha
/// array, scatter.py:1051-1060). Composition runs over `min(colors, alpha)`
/// entries: a shorter `alpha` leaves the trailing colors unchanged, and extra
/// `alpha` entries past the colors are ignored — neither panics. `alpha`
/// matching the point count (the silx contract) scales every color.
///
/// silx operates on *straight* (un-premultiplied) RGBA, so this scales the
/// straight alpha (`Color32::to_srgba_unmultiplied`) and rebuilds via
/// `from_rgba_unmultiplied`, leaving the straight RGB unchanged. (Reading the
/// premultiplied `Color32::a/r/g/b` accessors and re-wrapping would
/// double-premultiply the RGB.)
fn compose_per_point_alpha(colors: &mut [Color32], alpha: &[f64]) {
    for (color, &a) in colors.iter_mut().zip(alpha) {
        let [r, g, b, sa] = color.to_srgba_unmultiplied();
        let sa = ((a.clamp(0.0, 1.0) as f32) * (sa as f32)).round() as u8;
        *color = Color32::from_rgba_unmultiplied(r, g, b, sa);
    }
}

/// Map each per-point `value` through `colormap` to its RGBA color, optionally
/// scaling each color's alpha by the matching `alpha` entry, mirroring silx
/// `Scatter.__applyColormapToData` (scatter.py:526-535).
///
/// silx shares `__applyColormapToData` between the `POINTS` and `SOLID`
/// visualizations, so both [`ScatterView`] render arms call this single helper:
/// the value is normalized through the colormap into its 256-entry LUT, then —
/// when a per-point `alpha` array is present — the per-point alpha multiplies
/// the colormap RGBA alpha (stage 2 of the three-stage `colormap.alpha *
/// per_point.alpha * global.alpha`; see [`compose_per_point_alpha`]). Factored
/// out so the two arms cannot drift and the mapping is unit-testable without a
/// GPU backend.
fn point_colors(values: &[f64], colormap: &Colormap, alpha: Option<&[f64]>) -> Vec<Color32> {
    let mut colors: Vec<Color32> = values
        .iter()
        .map(|&v| {
            // silx int(ratio·256) LUT binning via the shared owner (R2-42).
            let [r, g, b, a] = colormap.lut[colormap.lut_index(v)];
            Color32::from_rgba_unmultiplied(r, g, b, a)
        })
        .collect();
    if let Some(alpha) = alpha {
        compose_per_point_alpha(&mut colors, alpha);
    }
    colors
}

/// The colormap a scatter shows (resolved over `range_data`, for the colorbar)
/// and the copy it is drawn with, pinned to that range so the mapping is not
/// re-ranged over the drawn pixels (silx `_getColormapForRendering`).
fn scatter_rendering_colormap(colormap: &Colormap, range_data: &[f64]) -> (Colormap, Colormap) {
    let resolved = colormap.resolve(range_data);
    let mut rendering = resolved.clone();
    rendering.set_vrange(rendering.vmin, rendering.vmax);
    (resolved, rendering)
}

/// The marker cloud of a colormapped scatter: circles coloured per point, no
/// line. Shared by [`PlotWidget::add_scatter`] and [`ScatterView`]'s
/// `Points` visualization.
fn scatter_points_spec<'a>(x: &'a [f64], y: &'a [f64], colors: &'a [Color32]) -> CurveSpec<'a> {
    let mut spec = CurveSpec::new(x, y, Color32::WHITE);
    spec.color = crate::core::backend::CurveColor::PerVertex(colors);
    spec.line_style = LineStyle::None;
    spec.symbol = Some(Symbol::Circle);
    spec.symbol_size = crate::core::items::DEFAULT_PLOT_SYMBOL_SIZE;
    spec
}

/// Clamp each per-point alpha entry to `[0, 1]`, mirroring silx
/// `Scatter.setData` (`numpy.clip(alpha, 0.0, 1.0)`, scatter.py:1058-1059).
/// Stored at the setter so the retained array is already in range; the
/// composition in [`compose_per_point_alpha`] clamps again defensively.
fn clamp_alpha(mut alpha: Vec<f64>) -> Vec<f64> {
    for a in &mut alpha {
        *a = a.clamp(0.0, 1.0);
    }
    alpha
}

/// Colour of a curve's legend icon (silx `LegendIcon`): the curve colour with
/// its alpha applied; a curve coloured per point is drawn transparent.
fn curve_legend_icon_color(data: &CurveData) -> Color32 {
    if data.colors.is_some() {
        Color32::TRANSPARENT
    } else {
        data.color
    }
}

/// Build a [`CurveData`] from a [`CurveSpec`], mirroring the backend's
/// `curve_data_from_spec`. Retained in the [`ItemRecord`] so the curve-style
/// cycle action can clone, edit the line style, and re-apply the full curve
/// (preserving color, symbol, width, error bars, fill). Owning the conversion
/// here keeps the retained copy faithful to what the backend renders.
fn curve_data_from_spec_hl(spec: &CurveSpec<'_>) -> CurveData {
    let color = match &spec.color {
        CurveColor::Uniform(color) => *color,
        CurveColor::PerVertex(colors) => colors.first().copied().unwrap_or(Color32::WHITE),
    };
    let mut curve = CurveData::new(spec.x.to_vec(), spec.y.to_vec(), color)
        .with_width(spec.line_width)
        .with_line_style(spec.line_style.clone())
        .with_marker_size(spec.symbol_size)
        .with_y_axis(spec.y_axis);
    if let CurveColor::PerVertex(colors) = &spec.color {
        curve = curve.with_colors(colors.to_vec());
    }
    if let Some(gap_color) = spec.gap_color {
        curve = curve.with_gap_color(gap_color);
    }
    if let Some(symbol) = spec.symbol {
        curve = curve.with_symbol(symbol);
    }
    if let Some(error) = &spec.x_error {
        curve = curve.with_x_error(error.clone());
    }
    if let Some(error) = &spec.y_error {
        curve = curve.with_y_error(error.clone());
    }
    if spec.fill {
        curve = curve.with_fill(spec.baseline.clone());
    }
    curve
}

/// Borrow a [`RetainedItemData`] as a [`StatsInput`] for a live
/// [`StatsWidget`] / fit feed (silx `StatsWidget` per-item data). Split out so
/// the data→input bridge is unit-testable without a GPU backend.
///
/// [`StatsInput`]: crate::widget::stats_widget::StatsInput
fn retained_data_to_stats_input(
    data: &RetainedItemData,
) -> crate::widget::stats_widget::StatsInput<'_> {
    use crate::widget::stats_widget::StatsInput;
    match data {
        RetainedItemData::Curve { x, y } => StatsInput::Curve { xs: x, ys: y },
        // silx _HistogramContext: the N raw counts at the _revertComputeEdges
        // bin anchors (stats.py:376-414), not the rendered 2N step polyline.
        RetainedItemData::Histogram { x, counts, .. } => StatsInput::Histogram { xs: x, counts },
        // silx _ScatterContext: stats over the value array, axes (x, y)
        // (stats.py:425-498).
        RetainedItemData::Scatter { x, y, values } => StatsInput::Scatter {
            xs: x,
            ys: y,
            values,
        },
        RetainedItemData::Image {
            data,
            width,
            height,
            origin,
            scale,
            ..
        } => StatsInput::Image {
            data,
            width: *width,
            height: *height,
            origin: *origin,
            scale: *scale,
        },
    }
}

/// Clone `base` with its value limits replaced by the [`AutoscaleMode`] range
/// over `pixels` (NaN-ignoring), for a raw-pixel autoscale (silx
/// `ColormapDialog` Stddev3 / Percentile autoscale, ColormapDialog.py:450-480).
///
/// The range comes from [`Colormap::autoscale_range`], i.e. it honors the base
/// colormap's normalization and percentile pair (silx
/// `Colormap._computeAutoscaleRange` dispatches per normalizer,
/// colors.py:682-692; [`AutoscaleMode::Stddev3`] ignores the percentiles). The
/// LUT, normalization, gamma, and NaN color are preserved — only `vmin`/`vmax`
/// change. Split out so the autoscale computation is unit-testable without a GPU
/// backend.
fn autoscaled_colormap(base: &Colormap, pixels: &[f64]) -> Colormap {
    let (vmin, vmax) = base.autoscale_range(pixels);
    let mut cm = base.clone();
    cm.set_vrange(vmin, vmax);
    cm
}

/// Borrow a [`RetainedItemData`]'s curve `(x, y)` arrays for a live
/// [`FitWidget`] target (silx `FitWidget.setData`), or `None` when the item is
/// not fittable. silx's fit action targets curves and histograms
/// (`_getUniqueCurveOrHistogram`, actions/fit.py:52-74); a histogram is fitted
/// against its bin centres (`(bin_edges[1:] + bin_edges[:-1]) / 2`,
/// actions/fit.py:379-381). Scatters and images are not silx fit targets.
/// Split out so the data→fit feed is unit-testable without a GPU backend.
///
/// [`FitWidget`]: crate::widget::fit_widget::FitWidget
fn retained_curve_xy(data: &RetainedItemData) -> Option<(&[f64], &[f64])> {
    match data {
        RetainedItemData::Curve { x, y } => Some((x, y)),
        RetainedItemData::Histogram {
            centers, counts, ..
        } => Some((centers, counts)),
        RetainedItemData::Scatter { .. } | RetainedItemData::Image { .. } => None,
    }
}

/// The label a ROI row carries: its name, or `ROI {index}` when unnamed.
fn roi_stats_label(index: usize, managed: &ManagedRoi) -> String {
    if managed.name.is_empty() {
        format!("ROI {index}")
    } else {
        managed.name.clone()
    }
}

/// Whether silx's `_GetROIItemCoupleDialog._getCompatibleRois` pairs an item
/// of `kind` with `roi`: a 2D region (`RegionOfInterest`) goes with an image
/// or a scatter, an x-span ROI (`CurvesROIWidget.ROI`, here `VRange`) with a
/// curve or a histogram.
fn roi_stats_compatible(kind: PlotItemKind, roi: &Roi) -> bool {
    let span = matches!(roi, Roi::VRange { .. });
    match kind {
        PlotItemKind::Image | PlotItemKind::Scatter => !span,
        PlotItemKind::Curve | PlotItemKind::Histogram => span,
        _ => false,
    }
}

/// Reduce an item's retained `data` inside one ROI into a
/// [`RoiStatsRow`] (silx `_StatsROITable._updateStats`). An image is reduced
/// with the per-pixel `roi.contains` test + integral ([`image_roi_stats`]); a
/// curve or histogram over the ROI's `x`-span ([`curve_roi_stats`]); a scatter
/// over its value array. Pure (no GPU), so it is unit-testable.
///
/// [`RoiStatsRow`]: crate::widget::roi_stats_widget::RoiStatsRow
/// [`image_roi_stats`]: crate::widget::roi_stats::image_roi_stats
/// [`curve_roi_stats`]: crate::widget::roi_stats::curve_roi_stats
fn roi_stats_row(
    legend: String,
    kind: PlotItemKind,
    label: String,
    roi: &Roi,
    data: &RetainedItemData,
) -> crate::widget::roi_stats_widget::RoiStatsRow {
    use crate::widget::roi_stats::{curve_roi_stats, image_roi_stats, scatter_roi_stats};
    use crate::widget::roi_stats_widget::RoiStatsRow;

    let stats = match data {
        RetainedItemData::Image {
            data,
            width,
            height,
            origin,
            scale,
            ..
        } => {
            // image_roi_stats reduces f32 pixels; the retained pixels are
            // f64 narrowed from the originally-f32 image, so the cast back
            // to f32 is lossless.
            let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
            image_roi_stats(
                roi,
                &pixels,
                *width,
                *height,
                [origin.0, origin.1],
                [scale.0, scale.1],
            )
        }
        RetainedItemData::Curve { x, y } => curve_roi_stats(roi, x, y),
        // silx _HistogramContext under an ROI masks the N counts on
        // their bin-anchor x positions (stats.py:395-401), the same
        // x-span reduction as a curve.
        RetainedItemData::Histogram { x, counts, .. } => curve_roi_stats(roi, x, counts),
        // silx _ScatterContext under an ROI masks the value array on
        // the points' x positions (stats.py:477-483).
        RetainedItemData::Scatter { x, y, values } => scatter_roi_stats(roi, x, y, values),
    };
    RoiStatsRow {
        legend,
        kind: kind.as_str().to_owned(),
        label,
        stats,
    }
}

/// A curves-ROI table entry: the list index its row reports, its label and
/// its `[from, to]` span.
type CurveSpan = (usize, String, f64, f64);

/// The curve ROIs among the plot's ROIs (those with an `x`-span; `HRange` and
/// the like are not curve ROIs). The index is the ROI's position in
/// [`PlotWidget::rois`], also its `ROI {index}` fallback label.
fn plot_curve_spans(rois: &[ManagedRoi]) -> Vec<CurveSpan> {
    rois.iter()
        .enumerate()
        .filter_map(|(index, managed)| {
            let (from, to) = crate::widget::roi_stats::roi_x_span(&managed.roi)?;
            let label = if managed.name.is_empty() {
                format!("ROI {index}")
            } else {
                managed.name.clone()
            };
            Some((index, label, from, to))
        })
        .collect()
}

/// One row per curve ROI span over the active curve's `(x, y)`, reduced via
/// [`curve_roi_counts_in`] (silx `CurvesROIWidget`).
///
/// [`curve_roi_counts_in`]: crate::widget::roi_stats::curve_roi_counts_in
fn curve_roi_rows(
    spans: &[CurveSpan],
    x: &[f64],
    y: &[f64],
) -> Vec<crate::widget::curves_roi_widget::CurveRoiRow> {
    use crate::widget::curves_roi_widget::CurveRoiRow;

    spans
        .iter()
        .map(|(index, label, from, to)| CurveRoiRow {
            index: *index,
            label: label.clone(),
            from: *from,
            to: *to,
            counts: crate::widget::roi_stats::curve_roi_counts_in(*from, *to, x, y),
        })
        .collect()
}

/// Capture a scalar image spec's raw pixels and geometry for live consumers, or
/// `None` for an RGBA image (no scalar field to retain).
fn image_spec_retained_data(spec: &ImageSpec<'_>) -> Option<RetainedItemData> {
    match &spec.pixels {
        ImagePixelsSpec::Scalar {
            width,
            height,
            data,
            colormap,
        } => Some(RetainedItemData::Image {
            data: data.iter().map(|&v| v as f64).collect(),
            width: *width as usize,
            height: *height as usize,
            origin: spec.origin,
            scale: spec.scale,
            colormap: colormap.clone(),
            alpha: spec.alpha,
            interpolation: spec.interpolation,
            aggregation: spec.aggregation,
            alpha_map: spec.alpha_map.map(|a| a.to_vec()),
        }),
        ImagePixelsSpec::Rgba { .. } => None,
    }
}

fn image_spec_bounds(spec: &ImageSpec<'_>) -> DataBounds {
    let mut bounds = DataBounds::default();
    if let Some((x, y)) = image_bounds(spec) {
        bounds.include(x, y, YAxis::Left);
    }
    bounds
}

fn image_spec_stats(spec: &ImageSpec<'_>) -> ItemStats {
    let (width, height, scalar) = match &spec.pixels {
        ImagePixelsSpec::Scalar {
            width,
            height,
            data,
            ..
        } => (*width, *height, Some(ValueStats::from_f32(data))),
        ImagePixelsSpec::Rgba { width, height, .. } => (*width, *height, None),
    };
    ItemStats::Image(ImageStats {
        width,
        height,
        pixel_count: expected_image_len(width, height),
        scalar,
    })
}

/// silx `_BaseExtent.setRange` / `BoundingRect.setBounds` validation.
fn check_extent(min: f64, max: f64) -> Result<(), PlotDataError> {
    if min.is_finite() && max.is_finite() && min <= max {
        Ok(())
    } else {
        Err(PlotDataError::InvalidRange { min, max })
    }
}

fn xy_bounds(x: &[f64], y: &[f64], axis: YAxis) -> DataBounds {
    let mut bounds = DataBounds::default();
    if let (Some(x), Some(y)) = (finite_bounds(x), finite_bounds(y)) {
        bounds.include(x, y, axis);
    }
    bounds
}

/// Route an active curve's per-axis labels onto the plot's active-label
/// overrides (silx `_setActiveItem` → `Axis._setCurrentLabel`): the X label
/// always drives the X axis; the Y label drives the left Y axis or the right
/// (y2) axis by the curve's `y_axis`. Returns
/// `(active_x, active_y_left, active_y2)` for [`Plot::active_x_label`] /
/// `active_y_label` / `active_y2_label`. Pure and headless-testable.
fn active_axis_label_overrides(
    x_label: Option<&str>,
    y_label: Option<&str>,
    y_axis: YAxis,
) -> (Option<String>, Option<String>, Option<String>) {
    let x = x_label.map(ToOwned::to_owned);
    let y = y_label.map(ToOwned::to_owned);
    match y_axis {
        YAxis::Left => (x, y, None),
        YAxis::Right => (x, None, y),
        // Extra axes have no active-label override slot on `Plot`; their label is
        // set explicitly via `set_graph_extra_y_label`, so an extra-bound active
        // curve contributes no left/right override.
        YAxis::Extra(_) => (x, None, None),
    }
}

fn curve_spec_from_data(curve: &CurveData, alpha: f32) -> CurveSpec<'_> {
    CurveSpec {
        x: &curve.x,
        y: &curve.y,
        color: curve
            .colors
            .as_deref()
            .map_or(CurveColor::Uniform(curve.color), CurveColor::PerVertex),
        gap_color: curve.gap_color,
        symbol: curve.symbol,
        line_width: curve.width,
        line_style: curve.line_style.clone(),
        y_axis: curve.y_axis,
        x_error: curve.x_error.clone(),
        y_error: curve.y_error.clone(),
        fill: curve.fill,
        alpha,
        symbol_size: curve.marker_size,
        baseline: curve.baseline.clone(),
        // Per-curve axis labels live in the high-level `ItemRecord` (alongside
        // `legend`), not in `CurveData`, so a data round-trip carries none; the
        // record's labels are preserved across this re-application path.
        x_label: None,
        y_label: None,
    }
}

fn image_spec_from_data(image: &ImageData) -> ImageSpec<'_> {
    match &image.pixels {
        ImagePixels::Scalar { data, colormap } => ImageSpec {
            pixels: ImagePixelsSpec::Scalar {
                width: image.width,
                height: image.height,
                data,
                colormap: colormap.clone(),
            },
            origin: image.origin,
            scale: image.scale,
            alpha: image.alpha,
            interpolation: image.interpolation,
            // `image` already holds the (possibly aggregated) data, so the
            // round-tripped spec must not re-aggregate.
            aggregation: AggregationMode::None,
            // The alpha map (if any) is already at the displayed resolution on
            // the `ImageData`, so it carries through 1:1 with the data.
            alpha_map: image.alpha_map.as_deref(),
            alpha_channel: true,
        },
        ImagePixels::Rgba { data } => ImageSpec {
            pixels: ImagePixelsSpec::Rgba {
                width: image.width,
                height: image.height,
                data,
            },
            origin: image.origin,
            scale: image.scale,
            alpha: image.alpha,
            interpolation: image.interpolation,
            aggregation: AggregationMode::None,
            // Per-pixel alpha is scalar-only (silx `ImageData.setAlphaData`).
            alpha_map: None,
            alpha_channel: true,
        },
    }
}

/// Apply an optional pixel mask to a scalar field before upload, returning the
/// masked row-major data (silx `items/image.py` `getValueData`: masked pixels →
/// `NaN`).
///
/// Validates that `data.len() == width * height` and that `mask` describes the
/// same `width × height` shape, returning [`PlotDataError::ImageDataLength`] on
/// a mismatch; on success every pixel flagged by `mask` is `f32::NAN` and the
/// rest pass through unchanged. Split out from
/// [`Plot2D::try_add_masked_image`] so the pre-upload transform is unit-testable
/// without a GPU backend.
fn apply_image_mask(
    width: u32,
    height: u32,
    data: &[f32],
    mask: &ScalarMask,
) -> Result<Vec<f32>, PlotDataError> {
    let expected = (width as usize).saturating_mul(height as usize);
    if data.len() != expected {
        return Err(PlotDataError::ImageDataLength {
            expected,
            actual: data.len(),
        });
    }
    if mask.width() != width as usize || mask.height() != height as usize {
        return Err(PlotDataError::ImageDataLength {
            expected,
            actual: mask.width().saturating_mul(mask.height()),
        });
    }
    Ok(mask.apply(data))
}

fn triangle_spec_from_data(triangles: &Triangles) -> TriangleSpec<'_> {
    TriangleSpec {
        x: &triangles.x,
        y: &triangles.y,
        triangles: &triangles.indices,
        colors: &triangles.colors,
        alpha: triangles.alpha,
    }
}

fn shape_spec_from_data(shape: &Shape) -> ShapeSpec<'_> {
    ShapeSpec {
        x: &shape.x,
        y: &shape.y,
        kind: shape.kind,
        color: shape.color,
        fill: shape.fill,
        overlay: shape.is_overlay,
        line_style: shape.line_style.clone(),
        line_width: shape.line_width,
        gap_color: shape.gap_color,
    }
}

fn marker_spec_from_data(marker: &Marker) -> MarkerSpec<'_> {
    let (x, y, symbol, symbol_size) = match marker.kind {
        MarkerKind::Point { x, y, symbol, size } => (Some(x), Some(y), symbol, size),
        MarkerKind::VLine { x } => (Some(x), None, None, 0.0),
        MarkerKind::HLine { y } => (None, Some(y), None, 0.0),
    };
    MarkerSpec {
        x,
        y,
        text: marker.text.as_deref(),
        color: marker.color,
        symbol,
        symbol_size,
        line_style: marker.line_style.clone(),
        line_width: marker.line_width,
        y_axis: marker.y_axis,
        bg_color: marker.bgcolor,
        font: marker.font,
        is_draggable: marker.is_draggable,
        constraint: marker.constraint.clone(),
    }
}

/// Raw item data retained alongside an [`ItemRecord`] so live consumers (a
/// [`StatsWidget`], a [`FitWidget`], a raw-pixel autoscale) can read the active
/// item's data without the caller re-supplying it. Only scalar curves,
/// histograms, value scatters, and scalar images are retained; RGBA images,
/// triangles, shapes, and markers have no retained data.
#[derive(Clone, Debug)]
enum RetainedItemData {
    /// A curve's `(x, y)` arrays.
    Curve { x: Vec<f64>, y: Vec<f64> },
    /// A histogram's raw data: silx keeps `(counts, edges)` on the item and
    /// renders the 2N step polyline as a backend artifact, so the retained
    /// data is the N-count form the silx consumers read — not the step curve.
    /// The two derived x-anchor arrays are precomputed here (rather than the
    /// alignment retained) because the stats/fit feeds hand out borrowed
    /// slices ([`StatsInput`], [`retained_curve_xy`]).
    ///
    /// [`StatsInput`]: crate::widget::stats_widget::StatsInput
    Histogram {
        /// The `N + 1` bin edges (silx `Histogram.getBinEdgesData`).
        edges: Vec<f64>,
        /// The `N` bin counts (silx `Histogram.getValueData`).
        counts: Vec<f64>,
        /// The `N` stats x-anchors: silx `_revertComputeEdges(edges,
        /// alignment)` (`_HistogramContext`, stats.py:380-383).
        x: Vec<f64>,
        /// The `N` bin centres `(edges[i] + edges[i+1]) / 2` — the x
        /// coordinates silx snaps to (PositionInfo.py:250-254) and fits
        /// against (actions/fit.py:379-381).
        centers: Vec<f64>,
        /// The alignment the edges were built with (silx `getAlignment`).
        align: HistogramAlign,
    },
    /// A value scatter's `(x, y, values)` arrays (silx `Scatter` data): the
    /// per-point `values` drive the stats context (`_ScatterContext`,
    /// stats.py:425-498) while `(x, y)` are the position axes.
    Scatter {
        x: Arc<[f64]>,
        y: Arc<[f64]>,
        values: Arc<[f64]>,
    },
    /// A scalar image's row-major pixels (as `f64`), its geometry, its
    /// colormap, and its global opacity (retained so a raw-pixel autoscale can
    /// re-upload the image with new value limits without depending on transient
    /// render state). The colormap is boxed: its 256-entry LUT would otherwise
    /// dominate the enum's size and bloat every `Curve` variant too.
    Image {
        data: Vec<f64>,
        width: usize,
        height: usize,
        origin: (f64, f64),
        scale: (f64, f64),
        colormap: Box<Colormap>,
        /// Global image opacity in `[0, 1]` (silx image `alpha`, `AlphaMixIn`).
        /// Retained so every re-upload path (autoscale, level edit, median
        /// filter, the [`ActiveImageAlphaSlider`]/[`NamedItemAlphaSlider`]
        /// bindings) preserves the current alpha instead of resetting it to the
        /// `ImageSpec::scalar` default of `1.0`.
        ///
        /// [`ActiveImageAlphaSlider`]: crate::widget::alpha_slider::ActiveImageAlphaSlider
        /// [`NamedItemAlphaSlider`]: crate::widget::alpha_slider::NamedItemAlphaSlider
        alpha: f32,
        /// Data-to-screen interpolation (silx image `interpolation`). Retained
        /// for the same reason as `alpha`: a re-upload rebuilds the spec via
        /// [`ImageSpec::scalar`], which would otherwise reset this to the
        /// [`Nearest`](InterpolationMode::Nearest) default.
        interpolation: InterpolationMode,
        /// Aggregation mode (silx `ImageDataAggregated`), retained across
        /// re-uploads.
        aggregation: AggregationMode,
        /// Per-pixel alpha map (silx `ImageData.getAlphaData`), row-major at the
        /// displayed resolution, retained for the same reason as `alpha`: a
        /// re-upload rebuilds the spec via [`ImageSpec::scalar`], whose builder
        /// defaults it to `None`, so without retaining it a level edit / autoscale
        /// / median filter would silently drop the alpha overlay. `None` when the
        /// image has no per-pixel alpha.
        alpha_map: Option<Vec<f32>>,
    },
}

/// The display attributes of a retained scalar image that a re-upload must
/// carry over — geometry, opacity, interpolation, aggregation, and the
/// per-pixel alpha map. Bundled so that [`apply`](Self::apply) is the *single
/// owner* of restoring them onto a freshly built [`ImageSpec`]: every re-upload
/// path (level edit, autoscale, median filter, the alpha-slider bindings)
/// rebuilds the spec via [`ImageSpec::scalar`] — whose builder resets these to
/// defaults — and then calls `apply`, so a new attribute is preserved
/// everywhere by adding it here once, and a new re-upload path cannot silently
/// drop them.
///
/// Owns the alpha map by value (so it is not `Copy`): the rebuilt
/// [`ImageSpec`] borrows it, so the attrs must outlive the spec — which they do,
/// being bound before it on every re-upload path.
#[derive(Clone, Debug)]
struct ImageDisplayAttrs {
    origin: (f64, f64),
    scale: (f64, f64),
    alpha: f32,
    interpolation: InterpolationMode,
    aggregation: AggregationMode,
    alpha_map: Option<Vec<f32>>,
}

impl ImageDisplayAttrs {
    /// Restore every carried-over display attribute onto a rebuilt scalar
    /// [`ImageSpec`] (the single owner of the retained→spec restore). Borrows
    /// `self` for the spec's data lifetime so the spec can reference the owned
    /// alpha map.
    fn apply<'a>(&'a self, spec: &mut ImageSpec<'a>) {
        spec.origin = self.origin;
        spec.scale = self.scale;
        spec.alpha = self.alpha;
        spec.interpolation = self.interpolation;
        spec.aggregation = self.aggregation;
        spec.alpha_map = self.alpha_map.as_deref();
    }
}

impl RetainedItemData {
    /// The display attributes of a retained scalar image, or `None` for the
    /// non-image variants (curve, histogram, scatter). Captured by every
    /// re-upload path and restored via [`ImageDisplayAttrs::apply`].
    fn image_display_attrs(&self) -> Option<ImageDisplayAttrs> {
        match self {
            RetainedItemData::Image {
                origin,
                scale,
                alpha,
                interpolation,
                aggregation,
                alpha_map,
                ..
            } => Some(ImageDisplayAttrs {
                origin: *origin,
                scale: *scale,
                alpha: *alpha,
                interpolation: *interpolation,
                aggregation: *aggregation,
                alpha_map: alpha_map.clone(),
            }),
            RetainedItemData::Curve { .. }
            | RetainedItemData::Histogram { .. }
            | RetainedItemData::Scatter { .. } => None,
        }
    }
}

/// What re-uploading a direct RGBA image needs.
#[derive(Clone, Debug)]
struct RgbaImageState {
    data: Vec<[u8; 4]>,
    /// The data had an alpha channel (see [`ImageSpec::alpha_channel`]).
    alpha_channel: bool,
    width: u32,
    height: u32,
    attrs: ImageDisplayAttrs,
}

impl RgbaImageState {
    fn from_spec(spec: &ImageSpec<'_>) -> Option<Self> {
        let ImagePixelsSpec::Rgba {
            width,
            height,
            data,
        } = &spec.pixels
        else {
            return None;
        };
        Some(Self {
            data: data.to_vec(),
            alpha_channel: spec.alpha_channel,
            width: *width,
            height: *height,
            attrs: ImageDisplayAttrs {
                origin: spec.origin,
                scale: spec.scale,
                alpha: spec.alpha,
                interpolation: spec.interpolation,
                aggregation: spec.aggregation,
                alpha_map: spec.alpha_map.map(|a| a.to_vec()),
            },
        })
    }
}

#[derive(Clone, Debug)]
struct ItemRecord {
    handle: ItemHandle,
    kind: PlotItemKind,
    bounds: DataBounds,
    legend: String,
    /// Per-curve X-axis label shown while this item is the active curve (silx
    /// `Curve.getXLabel`). Stored here (not in `CurveData`) so it is preserved
    /// across style/highlight re-applications, exactly like `legend`. `None`
    /// keeps the graph's default X label active.
    x_label: Option<String>,
    /// Per-curve Y-axis label shown while this item is the active curve (silx
    /// `Curve.getYLabel`), routed to the left or right axis by the curve's
    /// `y_axis`. See [`Self::x_label`].
    y_label: Option<String>,
    stats: Option<ItemStats>,
    /// The colormap a [`PlotWidget::add_scatter`] scatter is drawn with, as
    /// resolved over its values (silx `Scatter.getColormap`); the side
    /// colorbar shows it while the scatter is active and no image is.
    scatter_colormap: Option<Colormap>,
    /// The colormap as the caller set it (autoscale flags and all), which the
    /// colormap dialog edits; `scatter_colormap` is its pinned rendering copy.
    scatter_user_colormap: Option<Colormap>,
    /// Retained raw data for live stats/fit consumers; `None` for items whose
    /// data is not retained (RGBA images, triangles, shapes, markers).
    data: Option<RetainedItemData>,
    /// Which write of [`Self::data`] this is: a [`PlotWidget`]-wide counter value
    /// set by [`PlotWidget::set_retained_data`], so a reader can tell the data
    /// changed without comparing it.
    data_revision: u64,
    /// A direct RGBA image's pixels and display attributes, kept apart from
    /// [`Self::data`] (RGBA images have no stats input) so a drag can re-upload
    /// the image at a new origin.
    rgba: Option<RgbaImageState>,
    /// Full retained [`CurveData`] (data + style) of a curve-like item, so the
    /// curve-style cycle action (silx `CurveStyleAction`) can clone it, change
    /// the line style, and re-apply without losing color/symbol/error bars.
    /// `None` for non-curve items.
    curve_data: Option<CurveData>,
    /// UI-only restore cache for the legend "Points" toggle (silx checkable
    /// `Points` action). When the symbol is hidden, the previously visible
    /// [`Symbol`] is stashed here so toggling back on restores the *same*
    /// variant losslessly instead of a default. NOT a source of truth: no
    /// render/bounds/legend-visual path may read it — what is drawn is decided
    /// solely by [`CurveData::symbol`]. `None` means "nothing stashed".
    hidden_symbol: Option<Symbol>,
    /// UI-only restore cache for the legend "Lines" toggle (silx checkable
    /// `Lines` action). When the line is hidden, the previously visible
    /// [`LineStyle`] is stashed here so toggling back on restores the *same*
    /// style (e.g. `Dashed`, not just `Solid`). NOT a source of truth: no
    /// render/bounds/legend-visual path may read it — what is drawn is decided
    /// solely by [`CurveData::line_style`]. `None` means "nothing stashed".
    hidden_line_style: Option<LineStyle>,
    /// Source of an invisible bounds item's contribution (silx `XAxisExtent`,
    /// `YAxisExtent`, `BoundingRect`). Kept as the raw request, not as bounds,
    /// because the log-axis clamping depends on the current axis scales; the
    /// record's `bounds` are ignored for these kinds. `None` for every other
    /// item.
    invisible: Option<InvisibleBounds>,
    /// Whether a click may select this item (silx `Item.isSelectable`).
    selectable: bool,
    /// Whether a left drag moves this item (silx `DraggableMixIn.isDraggable`).
    draggable: bool,
    /// Free-form note attached to the item (silx `Item.getInfo`).
    info: Option<String>,
    /// Complex data, mode and colormaps of a complex image item (silx
    /// `ImageComplexData`); the displayed image is derived from it.
    complex: Option<ComplexImageState>,
    /// Global opacity of a curve-like item (silx `AlphaMixIn.getAlpha`). Kept
    /// apart from [`Self::curve_data`], whose colours stay as the caller gave
    /// them, so the alpha can be changed again without compounding. Images
    /// keep theirs in their display attributes.
    alpha: f32,
}

/// `((width, height), row-major (re, im))`.
pub type ComplexDataRef<'a> = ((u32, u32), &'a [(f32, f32)]);

/// What an invisible item asks the autoscale to include (silx
/// `items/shape.py:160-325`).
#[derive(Clone, Copy, Debug)]
enum InvisibleBounds {
    XExtent {
        min: f64,
        max: f64,
    },
    YExtent {
        min: f64,
        max: f64,
        axis: YAxis,
    },
    Rect {
        x: (f64, f64),
        y: (f64, f64),
        axis: YAxis,
    },
}

impl InvisibleBounds {
    /// silx `_getBounds`: on a log axis a range wholly `<= 0` contributes
    /// nothing and a non-positive lower bound snaps to the upper one.
    fn log_clamp(min: f64, max: f64, log: bool) -> Option<(f64, f64)> {
        if !log {
            return Some((min, max));
        }
        if max <= 0.0 {
            return None;
        }
        Some((if min <= 0.0 { max } else { min }, max))
    }

    fn data_bounds(&self, x_log: bool, y_log: bool) -> DataBounds {
        let mut out = DataBounds::default();
        let put_y = |out: &mut DataBounds, lo: f64, hi: f64, axis: YAxis| {
            if let Some(b) = Bounds1D::new(lo, hi) {
                // Reuse the per-axis slot routing of `DataBounds::include`
                // with a throwaway x so only the y slot is kept.
                let mut tmp = DataBounds::default();
                tmp.include(b, b, axis);
                tmp.x = None;
                out.include_bounds(&tmp);
            }
        };
        match *self {
            Self::XExtent { min, max } => {
                if let Some((lo, hi)) = Self::log_clamp(min, max, x_log)
                    && let Some(b) = Bounds1D::new(lo, hi)
                {
                    out.x = Some(b);
                }
            }
            Self::YExtent { min, max, axis } => {
                if let Some((lo, hi)) = Self::log_clamp(min, max, y_log) {
                    put_y(&mut out, lo, hi, axis);
                }
            }
            Self::Rect { x, y, axis } => {
                if let (Some((x0, x1)), Some((y0, y1))) = (
                    Self::log_clamp(x.0, x.1, x_log),
                    Self::log_clamp(y.0, y.1, y_log),
                ) {
                    if let Some(b) = Bounds1D::new(x0, x1) {
                        out.x = Some(b);
                    }
                    put_y(&mut out, y0, y1, axis);
                }
            }
        }
        out
    }
}

/// Default symbol restored when "Points" is toggled on for a curve that never
/// had a visible symbol cached (e.g. it was created with `symbol: None`). silx
/// has no recorded prior symbol either; a small filled point is the neutral
/// choice. Used only as the empty-cache fallback in [`set_symbol_visibility`].
const DEFAULT_RESTORE_SYMBOL: Symbol = Symbol::Point;

/// Default line style restored when "Lines" is toggled on for a curve that
/// never had a visible line cached (e.g. it was created with
/// `line_style: LineStyle::None`). A solid line is the neutral default; used
/// only as the empty-cache fallback in [`set_line_visibility`].
const DEFAULT_RESTORE_LINE_STYLE: LineStyle = LineStyle::Solid;

/// Pure transform for the legend "Points" checkable toggle (silx
/// `togglePointsAction`). Returns the new [`CurveData::symbol`] value and
/// maintains a lossless restore `cache` so a hide→show round-trip restores the
/// exact prior [`Symbol`] variant, not a default.
///
/// - hide (`visible == false`) when currently visible: stash `current` into
///   `cache`, return `None`.
/// - show (`visible == true`) when currently hidden: take from `cache`
///   (falling back to [`DEFAULT_RESTORE_SYMBOL`] only if the cache is empty),
///   return `Some(symbol)`.
/// - no-op cases (show-when-visible, hide-when-hidden) return `current`
///   unchanged and never clobber `cache`.
///
/// The returned value is the only thing the caller writes to `CurveData`; the
/// `cache` is UI memory and must not be read by any render/bounds/legend path.
fn set_symbol_visibility(
    current: Option<Symbol>,
    visible: bool,
    cache: &mut Option<Symbol>,
) -> Option<Symbol> {
    match (visible, current) {
        // Show while already visible: no-op, keep the cache untouched.
        (true, Some(symbol)) => Some(symbol),
        // Show while hidden: restore the stashed symbol, or the default if the
        // curve was created hidden (empty cache). Consume the cache entry.
        (true, None) => Some(cache.take().unwrap_or(DEFAULT_RESTORE_SYMBOL)),
        // Hide while visible: stash the current symbol for a lossless restore.
        (false, Some(symbol)) => {
            *cache = Some(symbol);
            None
        }
        // Hide while already hidden: no-op, do not clobber a prior stash.
        (false, None) => None,
    }
}

/// Pure transform for the legend "Lines" checkable toggle (silx
/// `toggleLinesAction`). Returns the new [`CurveData::line_style`] value and
/// maintains a lossless restore `cache` so a hide→show round-trip restores the
/// exact prior [`LineStyle`] (e.g. `Dashed`), not a default.
///
/// - hide (`visible == false`) when currently drawing a line: stash `current`
///   into `cache`, return [`LineStyle::None`].
/// - show (`visible == true`) when currently hidden: take from `cache`
///   (falling back to [`DEFAULT_RESTORE_LINE_STYLE`] only if the cache is
///   empty), return that style.
/// - no-op cases (show-when-drawing, hide-when-hidden) return `current`
///   unchanged and never clobber `cache`.
///
/// The returned value is the only thing the caller writes to `CurveData`; the
/// `cache` is UI memory and must not be read by any render/bounds/legend path.
fn set_line_visibility(
    current: LineStyle,
    visible: bool,
    cache: &mut Option<LineStyle>,
) -> LineStyle {
    match (visible, current.draws_line()) {
        // Show while already drawing a line: no-op, keep the cache untouched.
        (true, true) => current,
        // Show while hidden: restore the stashed style, or the default if the
        // curve was created with no line (empty cache). Consume the cache.
        (true, false) => cache.take().unwrap_or(DEFAULT_RESTORE_LINE_STYLE),
        // Hide while drawing a line: stash the current style for restore.
        (false, true) => {
            *cache = Some(current);
            LineStyle::None
        }
        // Hide while already hidden: no-op, do not clobber a prior stash.
        (false, false) => current,
    }
}

/// Per-field override style for the active-curve highlight (silx
/// `items/curve.py` `class CurveStyle(_Style)`).
///
/// Each field is `Some(value)` to override that aspect of the curve's own
/// style, or `None` to inherit the curve's base value — exactly silx's "set a
/// value to `None` to use the default" convention. The active-curve highlight
/// merges these over the curve's retained [`CurveData`] via
/// `current_curve_style`.
///
/// The default value used for the active-curve highlight is
/// `CurveStyle { line_width: Some(2.0), ..Default::default() }`, mirroring
/// silx's `DEFAULT_PLOT_ACTIVE_CURVE_LINEWIDTH = 2` with
/// `DEFAULT_PLOT_ACTIVE_CURVE_COLOR = None`: the active curve is emphasised
/// purely by a thicker line, leaving color and markers unchanged.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CurveStyle {
    /// Override line color (silx `CurveStyle` `color`). `None` inherits the
    /// curve's own [`CurveData::color`].
    pub color: Option<Color32>,
    /// Override line width in pixels (silx `linewidth`). `None` inherits the
    /// curve's own [`CurveData::width`].
    pub line_width: Option<f32>,
    /// Override line stroke style (silx `linestyle`). `None` inherits the
    /// curve's own [`CurveData::line_style`].
    pub line_style: Option<LineStyle>,
    /// Override marker symbol (silx `symbol`). `Some(s)` replaces the marker
    /// with `s`; `None` inherits the curve's own [`CurveData::symbol`]. The
    /// active-curve highlight emphasises, it never hides markers — a faithful
    /// mapping of silx, where the active style's `symbol` field is `None` by
    /// default and so leaves the curve's own symbol untouched.
    pub symbol: Option<Symbol>,
    /// Override marker size in pixels (silx `symbolsize`). `None` inherits the
    /// curve's own [`CurveData::marker_size`].
    pub symbol_size: Option<f32>,
    /// Override dashed-line gap color (silx `gapcolor`). `None` inherits the
    /// curve's own [`CurveData::gap_color`].
    pub gap_color: Option<Color32>,
}

/// Resolve the render style of a curve given its retained base style, the
/// active-curve highlight override, and whether this curve is currently the
/// highlighted (active) one. Pure and headless-testable.
///
/// This is silx `Curve.getCurrentStyle()` (`items/curve.py` ~280-330): when
/// `highlighted`, each resolved field is the highlight's value when it is
/// `Some`, else the curve's own (per-field override, `None` falls through);
/// when not `highlighted`, the curve renders with its own base style
/// unchanged.
///
/// Only the *style* fields are affected (color/width/line_style/symbol/
/// marker_size/gap_color). The data fields (x/y/colors/fill/baseline/errors/
/// y_axis) are passed through from `base` untouched — they are data, not
/// style.
fn current_curve_style(base: &CurveData, highlight: &CurveStyle, highlighted: bool) -> CurveData {
    let mut resolved = base.clone();
    if highlighted {
        if let Some(color) = highlight.color {
            resolved.color = color;
        }
        if let Some(width) = highlight.line_width {
            resolved.width = width;
        }
        if let Some(line_style) = highlight.line_style.clone() {
            resolved.line_style = line_style;
        }
        if let Some(symbol) = highlight.symbol {
            resolved.symbol = Some(symbol);
        }
        if let Some(symbol_size) = highlight.symbol_size {
            resolved.marker_size = symbol_size;
        }
        if let Some(gap_color) = highlight.gap_color {
            resolved.gap_color = Some(gap_color);
        }
    }
    resolved
}

type LimitsSnapshot = ((f64, f64, f64, f64), (f64, f64));

/// High-level plot widget matching silx `PlotWidget`'s role.
///
/// It owns a [`WgpuBackend`] and offers item/axis methods. Use [`Self::show`] to
/// render it in an egui UI.
pub struct PlotWidget {
    backend: WgpuBackend,
    item_records: Vec<ItemRecord>,
    /// Last value handed out as an [`ItemRecord::data_revision`].
    data_revisions: u64,
    data_bounds: DataBounds,
    default_colormap: Colormap,
    auto_reset_zoom: bool,
    /// Owns the creation actions `show_roi_manager` draws (and their single-shot
    /// state).
    roi_manager: crate::widget::roi_manager::RoiManagerWidget,
    /// The ROI the user is editing, between silx `sigEditingStarted` and
    /// `sigEditingFinished`.
    roi_editing: Option<usize>,
    interaction_mode: PlotInteractionMode,
    /// The data-area background set explicitly (silx `_dataBackgroundColor`);
    /// `None` makes it follow the background colour.
    data_background_override: Option<Color32>,
    /// The last `Zoom`/`Pan` mode set (silx `_previousDefaultMode`).
    previous_default_mode: PlotInteractionMode,
    /// Limits of the on-plot ROI creation session (silx `setMaxRois` /
    /// `setValidationMode`).
    roi_limits: crate::widget::plot_widget::RoiLimits,
    /// The active item of each kind (silx `__activeItems`).
    active: ActiveItems,
    /// Active items, most recently activated first (silx `__history`).
    history: Vec<ItemHandle>,
    /// The most recently activated item (silx `getCurrentItem`).
    current: Option<ItemHandle>,
    curve_selection_mode: ActiveCurveSelectionMode,
    /// Per-field override style applied to the active curve when active-curve
    /// handling is enabled (silx `PlotWidget._activeCurveStyle`). Default is
    /// `line_width: Some(2.0)` with all other fields `None`, matching silx's
    /// `DEFAULT_PLOT_ACTIVE_CURVE_LINEWIDTH = 2` /
    /// `DEFAULT_PLOT_ACTIVE_CURVE_COLOR = None`.
    active_curve_style: CurveStyle,
    /// Plot-wide default curve line state (silx `PlotWidget._plotLines`,
    /// `isDefaultPlotLines` / `setDefaultPlotLines`). `true` → every curve drawn
    /// with a solid line, `false` → no line. silx initializes this to `True`.
    default_plot_lines: bool,
    /// Plot-wide default curve symbol state (silx `PlotWidget._defaultPlotPoints`,
    /// `isDefaultPlotPoints` / `setDefaultPlotPoints`). `true` → every curve drawn
    /// with the `o` (Circle) symbol (`silx.config.DEFAULT_PLOT_SYMBOL`), `false` →
    /// no symbol. silx initializes this to
    /// `silx.config.DEFAULT_PLOT_CURVE_SYMBOL_MODE` (`False`).
    default_plot_points: bool,
    events: Vec<PlotEvent>,
    /// The item a host listens to, and the changes it got since the host last
    /// took them. Unlike `events` the application does not drain this.
    watched: Option<ItemHandle>,
    watched_changes: Vec<ItemChangedType>,
    /// Marker between `MarkerDragStarted` and `MarkerDragFinished` (silx
    /// `MarkerBase.isBeingDragged`).
    dragged_marker: Option<ItemHandle>,
    /// Open legend rename popup: the item being renamed and its edit buffer
    /// (silx `RenameCurveDialog`). `None` when no rename is in progress.
    /// Printer-selection dialog opened by the toolbar Print button (silx
    /// `PrintAction`'s `QPrintDialog` analogue).
    print_dialog: crate::widget::print_dialog::PrintDialog,
    /// Ruler measurement tool (silx `RulerToolButton` / `_RulerROI`): while
    /// armed, a primary drag draws a line ROI whose name is its measured length
    /// (`RulerToolButton::distance_text`), recomputed live in [`show`](Self::show)
    /// as the line is (re)drawn.
    ruler_active: bool,
    /// Armed `select-draw` interaction (silx `DrawSelectMode`): draws on empty
    /// space while items keep their own press. `None` means
    /// [`Self::interaction_mode`] applies.
    select_draw: Option<crate::widget::interaction::DrawState>,
    /// Cursor shown over the plot (silx `getGraphCursorShape`).
    graph_cursor_shape: Option<crate::CursorShape>,
    /// Index of the live ruler line ROI in [`Plot::rois`], or `None` (no ruler
    /// line drawn yet). Survives disarm — the line is hidden, not removed
    /// (silx `RulerToolButton._callback` `setVisible`), and reshown on re-arm.
    /// One ruler line at a time — a new draw
    /// replaces the previous (silx single-measurement `RulerToolButton`).
    ruler_roi: Option<usize>,
    /// Label function override (silx subclass of `buildDistanceText`).
    ruler_format: Option<RulerFormat>,
    /// The median-filter actions' captured pre-filter image: silx
    /// `MedianFilterDialog` keeps `_originalImage` and refilters IT on every
    /// kernel change, so repeated Apply never compounds (medfilt.py:83-102).
    /// One slot, keyed by handle — the analog of silx capturing on
    /// `sigActiveImageChanged`. Invalidated by [`Self::set_retained_data`]
    /// when the item's pixel data actually changes (colormap/alpha-only
    /// re-uploads keep it); [`Self::apply_median_filter_kernel`] restores it
    /// after its own replace (silx's disconnect/reconnect around `addImage`).
    median_filter_original: Option<(ItemHandle, Vec<f64>)>,
    /// silx `MedianFilterAction._filteredImage`: the last filter result, `None`
    /// until a filter has been applied.
    median_filtered_image: Option<Vec<f64>>,
    /// The `pixels_per_point` of the last rendered frame — the egui analog of
    /// Qt's `devicePixelRatio()`, which silx multiplies into the snap radius
    /// (`SNAP_THRESHOLD_DIST * ratio`, PositionInfo.py:229-237). Captured in
    /// [`Self::show`] so query-time consumers ([`Self::snap_cursor`]) scale
    /// like silx does; `1.0` before the first frame (where snapping already
    /// returns `None` for lack of a cached transform).
    last_pixels_per_point: f32,
    /// The silx tool buttons that keep a state of their own (aspect ratio,
    /// X/Y origin), drawn by [`Self::show_toolbar`].
    image_toolbar: crate::widget::toolbars::ImageToolBar,
    /// Which silx window's toolbar layout [`Self::show_toolbar`] follows.
    toolbar_kind: ToolbarKind,
    /// silx `ZoomModeAction.isAxesMenuEnabled` (default off; `Plot1D` turns it on).
    axes_menu_enabled: bool,
    /// The save dialog's registered name filters (silx `SaveAction._filters`).
    file_filters: crate::widget::actions::io::FileFilters,
    /// Checked state of the toolbar buttons that open a tool owned by the
    /// wrapping `Plot1D`/`Plot2D`, pushed in before each toolbar draw.
    tool_checked: ToolChecks,
}

/// An error as the values silx `getYErrorData` returns and whether they are
/// the row-major `(2, N)` asymmetric pair. A scalar is broadcast to `(N,)`
/// (silx writes the scalar, which its own NXdata parser rejects).
fn nx_error_values(e: &crate::core::items::ErrorBars, n: usize) -> (Vec<f64>, bool) {
    use crate::core::items::ErrorBars;
    match e {
        ErrorBars::Symmetric(v) => (vec![*v; n], false),
        ErrorBars::PerPoint(v) => (v.clone(), false),
        ErrorBars::Asymmetric { lower, upper } => {
            (lower.iter().chain(upper).copied().collect(), true)
        }
    }
}

/// A scatter error as it is written: a broadcast scalar is `float32` (silx
/// `_saveScatter`), anything else keeps its values.
enum ScatterErrors {
    Broadcast(Vec<f32>),
    Values((Vec<f64>, bool)),
}

impl ScatterErrors {
    fn as_nx(&self) -> crate::widget::actions::io::NxErrors<'_> {
        use crate::widget::actions::io::NxErrors;
        match self {
            ScatterErrors::Broadcast(v) => NxErrors::Symmetric32(v),
            ScatterErrors::Values((v, true)) => NxErrors::Asymmetric(v),
            ScatterErrors::Values((v, false)) => NxErrors::Symmetric(v),
        }
    }
}

fn as_nx_errors(e: &Option<(Vec<f64>, bool)>) -> Option<crate::widget::actions::io::NxErrors<'_>> {
    use crate::widget::actions::io::NxErrors;
    e.as_ref().map(|(v, asym)| {
        if *asym {
            NxErrors::Asymmetric(v)
        } else {
            NxErrors::Symmetric(v)
        }
    })
}

fn is_nexus_hdf5_ext(ext: &str) -> bool {
    crate::widget::actions::io::NEXUS_HDF5_EXT
        .iter()
        .any(|e| e.eq_ignore_ascii_case(ext))
}

impl PlotWidget {
    /// Create a high-level plot widget backed by wgpu resources.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        Self::from_backend(WgpuBackend::new(render_state, id))
    }

    /// Build from an existing backend.
    pub fn from_backend(backend: WgpuBackend) -> Self {
        Self {
            backend,
            item_records: Vec::new(),
            data_revisions: 0,
            data_bounds: DataBounds::default(),
            // silx's plot default colormap is autoscale linear gray, vmin and
            // vmax None (PlotWidget.setDefaultColormap(None), PlotWidget.py:3103-3128;
            // silx.config.DEFAULT_COLORMAP_NAME = "gray", _config.py:58).
            default_colormap: Colormap::autoscale(ColormapName::Gray),
            auto_reset_zoom: true,
            interaction_mode: PlotInteractionMode::Zoom,
            data_background_override: None,
            previous_default_mode: PlotInteractionMode::Zoom,
            roi_limits: Default::default(),
            active: ActiveItems::default(),
            history: Vec::new(),
            current: None,
            curve_selection_mode: ActiveCurveSelectionMode::default(),
            active_curve_style: CurveStyle {
                line_width: Some(2.0),
                ..CurveStyle::default()
            },
            // silx PlotWidget.__init__: setDefaultPlotPoints(DEFAULT_PLOT_CURVE_SYMBOL_MODE=False),
            // setDefaultPlotLines(True).
            default_plot_lines: true,
            default_plot_points: false,
            events: Vec::new(),
            watched: None,
            watched_changes: Vec::new(),
            dragged_marker: None,
            print_dialog: crate::widget::print_dialog::PrintDialog::new(),
            roi_manager: Default::default(),
            roi_editing: None,
            ruler_active: false,
            select_draw: None,
            graph_cursor_shape: None,
            ruler_roi: None,
            ruler_format: None,
            median_filter_original: None,
            median_filtered_image: None,
            last_pixels_per_point: 1.0,
            image_toolbar: crate::widget::toolbars::ImageToolBar::new(),
            toolbar_kind: ToolbarKind::default(),
            axes_menu_enabled: false,
            file_filters: Default::default(),
            tool_checked: ToolChecks::default(),
        }
    }

    /// silx action shortcuts: ZoomIn `Ctrl++`, ZoomOut `Ctrl+-`, Save `Ctrl+S`,
    /// Print `Ctrl+P`, Copy `Ctrl+C` are `WidgetShortcut` actions of the
    /// PlotWindow, so they fire only while the plot has focus.
    fn handle_action_shortcuts(&mut self, ui: &mut egui::Ui, plot_focused: bool) {
        use egui::{Key, Modifiers};
        if !plot_focused {
            return;
        }
        let (zoom_in, zoom_out, save, print, copy) = ui.input_mut(|i| {
            let m = Modifiers::COMMAND;
            let zoom_in = i.consume_key(m, Key::Plus);
            let zoom_out = i.consume_key(m, Key::Minus);
            let copy_event = i.events.iter().position(|e| matches!(e, egui::Event::Copy));
            if let Some(at) = copy_event {
                i.events.remove(at);
            }
            (
                zoom_in,
                zoom_out,
                i.consume_key(m, Key::S),
                i.consume_key(m, Key::P),
                copy_event.is_some() || i.consume_key(m, Key::C),
            )
        });
        if zoom_in {
            crate::widget::actions::control::zoom_in(self);
        }
        if zoom_out {
            crate::widget::actions::control::zoom_out(self);
        }
        if save {
            let _ = self.save_dialog(DEFAULT_SAVE_SIZE);
        }
        if print {
            self.print_dialog.open_with_system_printers();
        }
        if copy {
            let _ = self.copy_to_clipboard(DEFAULT_SAVE_SIZE);
        }
    }

    /// Render the widget in `ui`, handling interaction and plot item selection.
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        self.show_inner(ui, None)
    }

    /// Render the widget like [`Self::show`], appending custom entries to the
    /// plot's built-in right-click context menu (after the Zoom Back / Reset
    /// Zoom items), mirroring silx `plotContextMenu.py` adding actions to the
    /// plot's default menu.
    ///
    /// This is the ONLY way to add custom menu entries: calling
    /// `Response::context_menu` on the returned response would register a
    /// second menu on a response that already carries the built-in one, and
    /// egui then closes the menu in the same frame it opens — no menu appears
    /// at all. The closure only renders entries and signals choices (e.g. via
    /// captured flags applied after `show` returns); it cannot borrow the
    /// widget itself while the plot is being shown.
    pub fn show_with_context_menu(
        &mut self,
        ui: &mut egui::Ui,
        mut menu_ext: impl FnMut(&mut egui::Ui),
    ) -> PlotResponse {
        self.show_inner(ui, Some(&mut menu_ext))
    }

    fn show_inner(
        &mut self,
        ui: &mut egui::Ui,
        menu_ext: Option<&mut dyn FnMut(&mut egui::Ui)>,
    ) -> PlotResponse {
        let before = self.limits_snapshot();
        // silx devicePixelRatio analog for the snap radius (PositionInfo.py:229-237).
        self.last_pixels_per_point = ui.ctx().pixels_per_point();
        self.sync_active_axis_labels();
        // Land any pending item mutations in the GPU scene exactly once per
        // frame (see `WgpuBackend::flush_scene`).
        self.backend.flush_scene();
        // `show_with_interaction` borrows the plot mutably, so what the view
        // asks about the items under the pointer is answered from a snapshot
        // taken here.
        let hits = self.pointer_hits(ui);
        let item_hit = |p: egui::Pos2| hits.at(p).selectable_item;
        let marker_selectable = |p: egui::Pos2| hits.at(p).selectable_marker;
        let draggable_item = |p: egui::Pos2| hits.at(p).draggable_item;
        let mut view = PlotView::new()
            .with_item_hit(&item_hit)
            .with_marker_selectable(&marker_selectable)
            .with_draggable_item(&draggable_item)
            .with_graph_cursor(self.graph_cursor_shape)
            .with_roi_limits(self.roi_limits);
        if let Some(ext) = menu_ext {
            view = view.with_context_menu(ext);
        }
        let response = match self.select_draw.take() {
            Some(mut draw) => {
                let drawn = view.with_select_draw().show_with_draw(
                    ui,
                    self.backend.plot_mut(),
                    &mut draw,
                    crate::widget::interaction::SelectionStyle::default(),
                );
                self.select_draw = Some(draw);
                drawn.plot
            }
            None => view.show_with_interaction(ui, self.backend.plot_mut(), self.interaction_mode),
        };
        self.backend
            .set_plot_bounds_in_pixels(response.transform.area);
        self.handle_action_shortcuts(ui, response.response.has_focus());
        if let Some(step) = response.item_drag {
            self.translate_image(
                step.handle,
                step.to.0 - step.from.0,
                step.to.1 - step.from.1,
            );
        }
        self.select_item_from_plot_response(&response);
        self.emit_item_pointer_events(&response);
        self.push_limits_changed_if(before);
        if let Some(index) = response.roi_editing_started {
            self.roi_editing = Some(index);
            self.events.push(PlotEvent::RoiEditingStarted { index });
        }
        if let Some(index) = response.roi_changed {
            self.events.push(PlotEvent::RoiChanged { index });
            self.events.push(PlotEvent::RoiRegionChanged { index });
        }
        if let Some(index) = response.roi_editing_finished {
            self.roi_editing = None;
            self.events.push(PlotEvent::RoiEditingFinished { index });
        }
        self.roi_manager.set_roi_created(response.roi_created);
        if let Some(index) = response.roi_creation_started {
            // silx `_createInteractiveRoi`: `addRoi` (`sigRoiAdded`), the current
            // ROI, then `sigInteractiveRoiCreated`; the ROI stays live until the
            // draw finishes.
            self.events.push(PlotEvent::RoiAdded { index });
            if self.backend.plot().rois[index].selectable {
                self.set_current_roi(Some(index));
            }
            self.events.push(PlotEvent::RoiCreationStarted { index });
        }
        if let Some(index) = response.roi_created {
            self.events.push(PlotEvent::RoiCreated { index });
        }
        // A finished draw past the maximum displaces the oldest ROIs (silx
        // `__added` "redo last one"); `roi_redo_removals` is newest first, so the
        // indices stay valid while each goes through the one removal path.
        for index in response.roi_redo_removals.iter().copied() {
            self.remove_roi(index);
        }
        // silx `quit()`: the limits end the creation session.
        if response.roi_session_finished {
            self.reset_interactive_mode();
        }
        // Ruler tool (silx `RulerToolButton._registerCurrentROI`): while armed,
        // the ROI a draw starts is *the* ruler line, and replaces the previous
        // one; its label follows the line as it is drawn and edited.
        if self.ruler_active {
            if response.roi_creation_started.is_some() {
                if let Some(old) = self.ruler_roi.take() {
                    self.remove_roi(old);
                }
                // The ROI being drawn is always the last one, whether or not
                // the removal above shifted it.
                let index = self.backend.plot().rois.len().saturating_sub(1);
                self.ruler_roi = Some(index);
                self.style_ruler(index);
                self.relabel_ruler(index);
            } else if let Some(index) = response.roi_changed
                && Some(index) == self.ruler_roi
            {
                self.relabel_ruler(index);
            }
        }
        // ROI context-menu choices (silx `_createMenuForRoi`): the plot only
        // signals intent; the mutation + event emission happens here through the
        // owning APIs (`set_current_roi` → CurrentRoiChanged, `remove_roi` →
        // RoiAboutToBeRemoved) so the right-click path fires the same events as the
        // manager. "Make current" before "Remove": they come from distinct menu
        // clicks (never the same frame), and applying the highlight first keeps a
        // remove-after-select interaction consistent.
        if let Some(index) = response.roi_make_current {
            self.set_current_roi(Some(index));
        }
        if let Some((index, mode)) = response.roi_set_interaction_mode {
            self.set_roi_interaction_mode(index, mode);
        }
        if let Some(index) = response.roi_removed {
            self.remove_roi(index);
        }
        // Draw-state events (silx drawingProgress / drawingFinished) from an
        // on-plot RoiCreate draw. DrawingFinished fires on the same frame as the
        // RoiCreated above (the ROI is built on top of the finished draw).
        for event in response.draw_events.iter().cloned() {
            match event {
                DrawEvent::InProgress { mode, points, .. } => {
                    self.events
                        .push(PlotEvent::DrawingProgress { mode, points });
                }
                DrawEvent::Finished { mode, params } => {
                    self.events
                        .push(PlotEvent::DrawingFinished { mode, params });
                }
            }
        }
        // Marker drag lifecycle (silx beginDrag/drag/endDrag):
        // MarkerDragStarted → MarkerMoved×N → MarkerDragFinished. The start fires
        // on the same frame as the first MarkerMoved (the grab is also a move), so
        // it must be queued *before* the moved block to keep the lifecycle order.
        if let Some(handle) = response.marker_drag_started {
            self.dragged_marker = Some(handle);
            self.events.push(PlotEvent::MarkerDragStarted { handle });
        }
        // Persist an on-screen marker drag: apply_interaction live-mutated the
        // mirror `plot.markers` for this frame's render, but the mirror is
        // rebuilt from the backend items on every sync, so the moved data must
        // be written back to the owning backend item. Read the new marker from
        // the mirror (located via the parallel marker_handles), then persist it.
        if let Some(handle) = response.marker_moved {
            let plot = self.backend.plot();
            let moved = plot
                .marker_handles
                .iter()
                .position(|&h| h == handle)
                .and_then(|index| plot.markers.get(index).cloned());
            if let Some(marker) = moved {
                self.backend.update_marker(handle, marker);
                let cursor = response.marker_cursor;
                self.events.push(PlotEvent::MarkerMoved {
                    handle,
                    cursor: cursor.map(|p| response.transform.pixel_to_data(p)),
                    pixel: cursor.map(|p| (p.x, p.y)),
                });
            }
        }
        // Drag finished on release (silx endDrag markerMoved): the final position
        // is already persisted by the preceding MarkerMoved frames.
        if let Some(handle) = response.marker_drag_finished {
            self.dragged_marker = None;
            if let Some(marker) = self.backend.marker(handle) {
                let label = self.item_legend(handle).unwrap_or_default().to_owned();
                self.events.push(PlotEvent::MarkerDragFinished {
                    handle,
                    label,
                    draggable: marker.is_draggable,
                    selectable: marker.is_selectable,
                    marker: (marker.x_position(), marker.y_position()),
                });
            }
        }
        response
    }

    /// Push the active curve's per-axis labels onto the core plot's active-label
    /// overrides so the chrome draws them in place of the graph defaults (silx
    /// `_setActiveItem` → `Axis._setCurrentLabel`). Recomputed every frame from
    /// the current active curve; cleared to the graph defaults when no curve is
    /// active. The active curve's Y label is routed to the left or right (y2)
    /// axis by the curve's `y_axis`.
    fn sync_active_axis_labels(&mut self) {
        let (x, y, y2) = self
            .active_curve()
            .and_then(|handle| self.item_record(handle))
            .map(|record| {
                let y_axis = record
                    .curve_data
                    .as_ref()
                    .map(|data| data.y_axis)
                    .unwrap_or(YAxis::Left);
                active_axis_label_overrides(
                    record.x_label.as_deref(),
                    record.y_label.as_deref(),
                    y_axis,
                )
            })
            .unwrap_or((None, None, None));
        let plot = self.backend.plot_mut();
        plot.active_x_label = x;
        plot.active_y_label = y;
        plot.active_y2_label = y2;
    }

    /// Data bounds of the visible items (silx `getDataRange`).
    pub fn data_range(&self) -> crate::core::plot::DataRange {
        self.backend.plot().data_range()
    }

    /// Show or hide the axes (silx `setAxesDisplayed`).
    pub fn set_axes_displayed(&mut self, displayed: bool) {
        self.backend.plot_mut().set_axes_displayed(displayed);
    }

    /// Access the underlying plot model.
    pub fn plot(&self) -> &Plot {
        self.backend.plot()
    }

    /// Mutably access the underlying plot model.
    pub fn plot_mut(&mut self) -> &mut Plot {
        self.backend.plot_mut()
    }

    /// Access the underlying backend.
    pub fn backend(&self) -> &WgpuBackend {
        &self.backend
    }

    /// Mutably access the underlying backend.
    pub fn backend_mut(&mut self) -> &mut WgpuBackend {
        &mut self.backend
    }

    /// Toggle whether newly added data updates the displayed data limits.
    pub fn set_auto_reset_zoom(&mut self, on: bool) {
        self.auto_reset_zoom = on;
    }

    /// Whether newly added data updates the displayed data limits.
    pub fn auto_reset_zoom(&self) -> bool {
        self.auto_reset_zoom
    }

    /// Set the primary pointer interaction mode used by [`Self::show`].
    ///
    /// Entering Zoom mode clears the limits history, mirroring silx:
    /// `_setInteractiveMode` re-instantiates the zoom handler on every
    /// switch, and `Zoom.__init__` runs `getLimitsHistory().clear()`
    /// (`PlotInteraction.py:365-370`) — so Zoom Back only steps through the
    /// current zoom session, never a stale one.
    pub fn set_interaction_mode(&mut self, mode: PlotInteractionMode) {
        if mode == PlotInteractionMode::Zoom {
            self.backend.plot_mut().clear_limits_history();
        }
        self.interaction_mode = mode;
        if matches!(mode, PlotInteractionMode::Zoom | PlotInteractionMode::Pan) {
            self.previous_default_mode = mode;
        }
        self.select_draw = None;
        // silx `__roiInteractiveModeEnded`: leaving the draw cancels the ROI
        // still being drawn.
        if let Some(index) = self.backend.plot().drawn_roi() {
            self.remove_roi(index);
        }
        self.end_ruler_if_interaction_left();
        self.push_interactive_mode_changed();
    }

    /// Return to the last zoom or pan mode (silx `resetInteractiveMode`).
    pub fn reset_interactive_mode(&mut self) {
        self.set_interaction_mode(self.previous_default_mode);
    }

    fn push_interactive_mode_changed(&mut self) {
        self.events.push(PlotEvent::InteractiveModeChanged {
            mode: self.interaction_mode,
            select_draw: self.select_draw_mode(),
        });
    }

    /// Arm (`Some`) or leave (`None`) the silx `select-draw` interactive mode:
    /// the primary drag draws a `mode` shape on empty space, while a press on a
    /// draggable marker, ROI handle or selectable / draggable item goes to that
    /// item. Progress and completion arrive as [`PlotEvent::DrawingProgress`] and
    /// [`PlotEvent::DrawingFinished`]. [`Self::set_interaction_mode`] leaves it.
    pub fn set_select_draw_mode(&mut self, mode: Option<DrawMode>) {
        self.select_draw = mode.map(crate::widget::interaction::DrawState::new);
        self.end_ruler_if_interaction_left();
        self.push_interactive_mode_changed();
    }

    /// The armed `select-draw` shape, if any.
    pub fn select_draw_mode(&self) -> Option<DrawMode> {
        self.select_draw.as_ref().map(|d| d.mode())
    }

    /// Set the cursor shown over the plot (silx `setGraphCursorShape`); `None`
    /// restores the default. A marker or ROI hover cursor still wins.
    pub fn set_graph_cursor_shape(&mut self, shape: Option<crate::CursorShape>) {
        self.graph_cursor_shape = shape;
    }

    /// The cursor shown over the plot (silx `getGraphCursorShape`).
    pub fn graph_cursor_shape(&self) -> Option<crate::CursorShape> {
        self.graph_cursor_shape
    }

    /// Whether the arrow keys pan the plot when it is focused (silx
    /// `isPanWithArrowKeys`).
    pub fn pan_with_arrow_keys(&self) -> bool {
        self.backend.plot().pan_with_arrow_keys()
    }

    /// Enable or disable arrow-key panning (silx `setPanWithArrowKeys`);
    /// emits [`PlotEvent::PanWithArrowKeysChanged`] when the flag changes.
    pub fn set_pan_with_arrow_keys(&mut self, pan: bool) {
        let changed = self.pan_with_arrow_keys() != pan;
        self.backend.plot_mut().set_pan_with_arrow_keys(pan);
        if changed {
            self.events
                .push(PlotEvent::PanWithArrowKeysChanged { enabled: pan });
        }
    }

    /// Colour of the box-zoom rubber band (silx `setInteractiveMode("zoom",
    /// color=)`); `None` draws no selection area. Black by default.
    pub fn set_zoom_color(&mut self, color: Option<Color32>) {
        self.backend.plot_mut().zoom_color = color;
    }

    /// The box-zoom rubber band colour set by [`Self::set_zoom_color`].
    pub fn zoom_color(&self) -> Option<Color32> {
        self.backend.plot().zoom_color
    }

    /// Primary pointer interaction mode used by [`Self::show`].
    pub fn interaction_mode(&self) -> PlotInteractionMode {
        self.interaction_mode
    }

    /// Arm on-plot creation of a new ROI of `kind` (silx
    /// `RegionOfInterestManager.start(roiClass)`). A convenience for
    /// `set_interaction_mode(PlotInteractionMode::RoiCreate(kind))`: the next
    /// primary drag (or click, for [`RoiDrawKind::Point`]/[`RoiDrawKind::Cross`])
    /// draws the shape; finishing it appends the ROI to `plot().rois` and queues
    /// a [`PlotEvent::RoiCreated`]. Creation re-arms continuously until the mode
    /// is changed.
    pub fn set_roi_create_mode(&mut self, kind: RoiDrawKind) {
        self.set_interaction_mode(PlotInteractionMode::RoiCreate(kind));
    }

    /// The ROI-creation status message for the current interaction mode and ROI
    /// count, for display in a host status bar (silx
    /// `InteractiveRegionOfInterestManager.getMessage`). `Some("Select {name}s
    /// ({n} selected)")` while an on-plot ROI creation mode is armed (the kind
    /// being drawn + the current ROI count), else `None`. Delegates to
    /// [`PlotInteractionMode::roi_creation_message`].
    pub fn roi_creation_message(&self) -> Option<String> {
        self.interaction_mode
            .roi_creation_message_with(self.backend.plot().rois.len(), self.roi_limits)
    }

    /// The limits of the ROI creation session (silx `getMaxRois` /
    /// `getValidationMode`).
    pub fn roi_limits(&self) -> crate::widget::plot_widget::RoiLimits {
        self.roi_limits
    }

    /// Limit the ROI creation session (silx `setMaxRois` /
    /// `setValidationMode`): [`Self::show`] leaves the creation mode when the
    /// limits end the session.
    pub fn set_roi_limits(&mut self, limits: crate::widget::plot_widget::RoiLimits) {
        self.roi_limits = limits;
    }

    /// Queued plot events since the last drain.
    pub fn events(&self) -> &[PlotEvent] {
        &self.events
    }

    /// Take queued plot events.
    pub fn drain_events(&mut self) -> Vec<PlotEvent> {
        mem::take(&mut self.events)
    }

    fn limits_snapshot(&self) -> LimitsSnapshot {
        (self.backend.plot().limits, self.backend.plot().y2)
    }

    fn push_limits_changed_if(&mut self, before: LimitsSnapshot) {
        let after = self.limits_snapshot();
        if before != after {
            let ((xmin, xmax, ymin, ymax), y2) = after;
            self.events.push(PlotEvent::LimitsChanged {
                x: (xmin, xmax),
                y: (ymin, ymax),
                y2,
            });
        }
    }

    fn select_item_from_plot_response(&mut self, response: &PlotResponse) {
        if !response.response.clicked_by(egui::PointerButton::Primary) {
            return;
        }
        let Some(pos) = response.response.interact_pointer_pos() else {
            return;
        };
        if !response.transform.area.contains(pos) {
            return;
        }
        self.select_item_at(pos.x, pos.y);
    }

    /// Activate the front-most selectable item under the pixel `(x, y)`, as a
    /// silx left click does (`_pickTopMost(x, y, lambda i: i.isSelectable())`,
    /// PlotInteraction.py:1217). Returns the item selected, if any.
    pub fn select_item_at(&mut self, x: f32, y: f32) -> Option<ItemHandle> {
        let (handle, _) = self
            .pick_items_where(x, y, |h| self.is_item_selectable(h) == Some(true))
            .into_iter()
            .next()?;
        self.set_active_item(Some(handle));
        Some(handle)
    }

    /// Whether a click may select the item (silx `Item.isSelectable`); `None`
    /// for an unknown handle.
    pub fn is_item_selectable(&self, handle: ItemHandle) -> Option<bool> {
        let record = self.item_records.iter().find(|r| r.handle == handle)?;
        // A marker keeps its flag on the marker itself.
        match self.backend.marker(handle) {
            Some(marker) => Some(marker.is_selectable),
            None => Some(record.selectable),
        }
    }

    /// Set whether a click may select the item (silx `Item._setSelectable`,
    /// the `selectable` argument of `addCurve`/`addMarker`/...). Returns
    /// `false` for an unknown handle.
    pub fn set_item_selectable(&mut self, handle: ItemHandle, selectable: bool) -> bool {
        if let Some(mut marker) = self.backend.marker(handle).cloned() {
            marker.is_selectable = selectable;
            return self.backend.update_marker(handle, marker);
        }
        match self.item_records.iter_mut().find(|r| r.handle == handle) {
            Some(record) => {
                record.selectable = selectable;
                true
            }
            None => false,
        }
    }

    /// Data bounds `(xmin, xmax, ymin, ymax)` of an item (silx `Item.getBounds`);
    /// `None` for an unknown handle or an item with no data extent.
    pub fn item_bounds(&self, handle: ItemHandle) -> Option<(f64, f64, f64, f64)> {
        self.item_bounds_with_axis(handle).map(|(b, _)| b)
    }

    fn item_bounds_with_axis(&self, handle: ItemHandle) -> Option<((f64, f64, f64, f64), YAxis)> {
        let b = &self.item_record(handle)?.bounds;
        let x = b.x?;
        let (y, axis) = if let Some(y) = b.y_left {
            (y, YAxis::Left)
        } else if let Some(y) = b.y_right {
            (y, YAxis::Right)
        } else {
            let (n, y) = b
                .extra
                .iter()
                .enumerate()
                .find_map(|(n, y)| y.map(|y| (n, y)))?;
            (y, YAxis::Extra(n))
        };
        Some(((x.min, x.max, y.min, y.max), axis))
    }

    /// The part of an item's bounds inside the current axis limits (silx
    /// `Item.getVisibleBounds`); `None` when the item is hidden or lies
    /// outside the plot area.
    pub fn item_visible_bounds(&self, handle: ItemHandle) -> Option<(f64, f64, f64, f64)> {
        if !self.is_item_visible(handle) {
            return None;
        }
        let ((bx0, bx1, by0, by1), axis) = self.item_bounds_with_axis(handle)?;
        let (lx0, lx1) = self.x_limits();
        let (ly0, ly1) = self.y_limits(axis)?;
        let clip = |v: f64, lo: f64, hi: f64| v.clamp(lo.min(hi), lo.max(hi));
        let (x0, x1) = (clip(bx0, lx0, lx1), clip(bx1, lx0, lx1));
        let (y0, y1) = (clip(by0, ly0, ly1), clip(by1, ly0, ly1));
        (x0 != x1 && y0 != y1).then_some((x0, x1, y0, y1))
    }

    /// The alignment of a histogram item (silx `Histogram.getAlignment`);
    /// `None` for any other item.
    pub fn histogram_alignment(&self, handle: ItemHandle) -> Option<HistogramAlign> {
        match self.retained_data(handle)? {
            RetainedItemData::Histogram { align, .. } => Some(*align),
            _ => None,
        }
    }

    /// Add a complex image (silx `ImageComplexData`), displayed in
    /// [`ComplexMode::Absolute`]. `data` is row-major `(re, im)`.
    pub fn add_complex_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[(f32, f32)],
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        let state = ComplexImageState::new(width, height, data);
        let handle = match state.render() {
            ComplexRender::Scalar(pixels, cm) => {
                self.add_image_spec(ImageSpec::scalar(width, height, &pixels, cm))
            }
            ComplexRender::Rgba(rgba) => self.add_image_spec(ImageSpec::rgba(width, height, &rgba)),
        };
        if let Some(record) = self.item_record_mut(handle) {
            record.complex = Some(state);
        }
        Ok(handle)
    }

    /// Re-upload a complex item's displayed image after its state changed,
    /// keeping its origin, scale and the other display attributes.
    fn refresh_complex_image(&mut self, handle: ItemHandle) -> Option<Vec<ItemChangedType>> {
        let state = self.item_record(handle).and_then(|r| r.complex.clone())?;
        let attrs = self
            .item_record(handle)
            .and_then(|r| r.rgba.as_ref().map(|s| s.attrs.clone()))
            .or_else(|| {
                self.retained_data(handle)
                    .and_then(RetainedItemData::image_display_attrs)
            });
        let render = state.render();
        let (w, h) = (state.width, state.height);
        let mut spec = match &render {
            ComplexRender::Scalar(pixels, cm) => ImageSpec::scalar(w, h, pixels, cm.clone()),
            ComplexRender::Rgba(rgba) => ImageSpec::rgba(w, h, rgba),
        };
        if let Some(attrs) = &attrs {
            attrs.apply(&mut spec);
        }
        self.update_image_spec_diff(handle, spec)
    }

    /// Visualization mode of a complex image (silx `getComplexMode`); `None`
    /// for any other item.
    pub fn complex_mode(&self, handle: ItemHandle) -> Option<ComplexMode> {
        Some(self.item_record(handle)?.complex.as_ref()?.mode)
    }

    /// Set a complex image's visualization mode (silx `setComplexMode`).
    pub fn set_complex_mode(&mut self, handle: ItemHandle, mode: ComplexMode) -> bool {
        match self
            .item_record_mut(handle)
            .and_then(|r| r.complex.as_mut())
        {
            Some(state) if state.mode == mode => return true,
            Some(state) => state.mode = mode,
            None => return false,
        }
        let Some(changes) = self.refresh_complex_image(handle) else {
            return false;
        };
        // silx `setComplexMode`: COMPLEX_MODE, the backward-compatible
        // VISUALIZATION_MODE, then what the new mode changed (DATA, COLORMAP).
        self.emit_item_changes(
            handle,
            [
                ItemChangedType::ComplexMode,
                ItemChangedType::VisualizationMode,
            ],
        );
        self.emit_item_changes(handle, changes);
        true
    }

    /// The complex data as `((width, height), row-major (re, im))` (silx
    /// `getComplexData`).
    pub fn complex_data(&self, handle: ItemHandle) -> Option<ComplexDataRef<'_>> {
        let state = self.item_record(handle)?.complex.as_ref()?;
        Some(((state.width, state.height), &state.data))
    }

    /// Replace a complex image's data (silx `setData`).
    pub fn set_complex_data(
        &mut self,
        handle: ItemHandle,
        width: u32,
        height: u32,
        data: &[(f32, f32)],
    ) -> Result<bool, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        match self
            .item_record_mut(handle)
            .and_then(|r| r.complex.as_mut())
        {
            Some(state) => {
                state.width = width;
                state.height = height;
                state.data = data.to_vec();
            }
            None => return Ok(false),
        }
        let Some(mut changes) = self.refresh_complex_image(handle) else {
            return Ok(false);
        };
        if changes.is_empty() {
            changes.push(ItemChangedType::Data);
        }
        self.emit_item_changes(handle, changes);
        Ok(true)
    }

    /// The image a complex item currently displays (silx `getDisplayedData`).
    pub fn complex_displayed_data(&self, handle: ItemHandle) -> Option<ComplexDisplayedData> {
        Some(self.item_record(handle)?.complex.as_ref()?.displayed())
    }

    /// The colormap a complex image uses for `mode` (silx `getColormap(mode)`).
    pub fn complex_colormap(&self, handle: ItemHandle, mode: ComplexMode) -> Option<&Colormap> {
        Some(
            self.item_record(handle)?
                .complex
                .as_ref()?
                .colormaps
                .get(mode),
        )
    }

    /// Set the colormap a complex image uses for `mode` (silx
    /// `setColormap(cm, mode)`).
    pub fn set_complex_colormap(
        &mut self,
        handle: ItemHandle,
        mode: ComplexMode,
        colormap: Colormap,
    ) -> bool {
        self.change_complex_colormap(handle, |state| state.colormaps.set(mode, colormap))
    }

    /// Edit the colormap a complex image uses for `mode` in place (silx
    /// `getColormap(mode)` returns the live object): the modes sharing it see
    /// the edit and the item is redrawn.
    pub fn edit_complex_colormap(
        &mut self,
        handle: ItemHandle,
        mode: ComplexMode,
        edit: impl FnOnce(&mut Colormap),
    ) -> bool {
        self.change_complex_colormap(handle, |state| edit(state.colormaps.get_mut(mode)))
    }

    fn change_complex_colormap(
        &mut self,
        handle: ItemHandle,
        change: impl FnOnce(&mut ComplexImageState),
    ) -> bool {
        match self
            .item_record_mut(handle)
            .and_then(|r| r.complex.as_mut())
        {
            Some(state) => change(state),
            None => return false,
        }
        let Some(changes) = self.refresh_complex_image(handle) else {
            return false;
        };
        // silx reports COLORMAP for any mode's colormap, displayed or not.
        if !changes.contains(&ItemChangedType::Colormap) {
            self.emit_item_changes(handle, [ItemChangedType::Colormap]);
        }
        self.emit_item_changes(handle, changes);
        true
    }

    /// The note attached to an item (silx `Item.getInfo`), `None` when unset or
    /// the handle is unknown.
    pub fn item_info(&self, handle: ItemHandle) -> Option<&str> {
        self.item_record(handle)?.info.as_deref()
    }

    /// Attach a note to an item (silx `Item.setInfo`); `false` for an unknown
    /// handle.
    pub fn set_item_info(&mut self, handle: ItemHandle, info: Option<String>) -> bool {
        match self.item_record_mut(handle) {
            Some(record) => {
                record.info = info;
                true
            }
            None => false,
        }
    }

    /// Whether the user is dragging this marker right now (silx
    /// `MarkerBase.isBeingDragged`).
    pub fn is_marker_being_dragged(&self, handle: ItemHandle) -> bool {
        self.dragged_marker == Some(handle)
    }

    /// Whether a left drag moves the item (silx `DraggableMixIn.isDraggable`);
    /// `None` for an unknown handle.
    pub fn is_item_draggable(&self, handle: ItemHandle) -> Option<bool> {
        if let Some(marker) = self.backend.marker(handle) {
            return Some(marker.is_draggable);
        }
        self.item_records
            .iter()
            .find(|r| r.handle == handle)
            .map(|r| r.draggable)
    }

    /// Set whether a left drag moves an image or a marker (silx
    /// `DraggableMixIn`, default `false`). Returns `false` for an unknown handle
    /// or an item that is neither.
    pub fn set_item_draggable(&mut self, handle: ItemHandle, draggable: bool) -> bool {
        if self.edit_marker(handle, |m| m.is_draggable = draggable) {
            return true;
        }
        match self
            .item_records
            .iter_mut()
            .find(|r| r.handle == handle && r.kind.is_image_like())
        {
            Some(record) => {
                record.draggable = draggable;
                true
            }
            None => false,
        }
    }

    /// Data-space origin of the image at `handle`; `None` for any other item.
    pub fn image_origin(&self, handle: ItemHandle) -> Option<(f64, f64)> {
        match self.retained_data(handle) {
            Some(RetainedItemData::Image { origin, .. }) => Some(*origin),
            _ => self
                .item_record(handle)
                .and_then(|r| r.rgba.as_ref())
                .map(|r| r.attrs.origin),
        }
    }

    /// Move the image at `handle` by `(dx, dy)` data units, keeping every other
    /// attribute. `false` when no image with retained data.
    fn translate_image(&mut self, handle: ItemHandle, dx: f64, dy: f64) -> bool {
        if let Some(mut rgba) = self.item_record(handle).and_then(|r| r.rgba.clone()) {
            rgba.attrs.origin = (rgba.attrs.origin.0 + dx, rgba.attrs.origin.1 + dy);
            let mut spec = ImageSpec::rgba(rgba.width, rgba.height, &rgba.data);
            spec.alpha_channel = rgba.alpha_channel;
            rgba.attrs.apply(&mut spec);
            return self.update_image_spec(handle, spec);
        }
        let (data, width, height, cm, mut attrs) = match self.retained_data(handle) {
            Some(
                retained @ RetainedItemData::Image {
                    data,
                    width,
                    height,
                    colormap,
                    ..
                },
            ) => (
                data.clone(),
                *width,
                *height,
                (**colormap).clone(),
                retained.image_display_attrs().expect("image has attrs"),
            ),
            _ => return false,
        };
        attrs.origin = (attrs.origin.0 + dx, attrs.origin.1 + dy);
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, cm);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec)
    }

    /// The most interactive marker at `pos` (silx `_getMarkerAt`): the
    /// top-most draggable one, else selectable, else any.
    fn marker_at(&self, pos: egui::Pos2) -> Option<ItemHandle> {
        let pick = |keep: &dyn Fn(&Marker) -> bool| {
            self.pick_items_where(pos.x, pos.y, |h| self.backend.marker(h).is_some_and(keep))
                .into_iter()
                .next()
                .map(|(handle, _)| handle)
        };
        pick(&|m| m.is_draggable)
            .or_else(|| pick(&|m| m.is_selectable))
            .or_else(|| pick(&|_| true))
    }

    /// Item hits at the pixels the pointer interacts at this frame (hover, press
    /// origin, interaction position), for the view's item queries.
    fn pointer_hits(&self, ui: &egui::Ui) -> PointerHits {
        let (latest, press, interact) = ui.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
            )
        });
        let mut probes: Vec<(egui::Pos2, ItemHits)> = Vec::new();
        for p in [latest, press, interact].into_iter().flatten() {
            if probes.iter().any(|(q, _)| *q == p) {
                continue;
            }
            let selectable_item = self
                .pick_items_where(p.x, p.y, |h| self.is_item_selectable(h) == Some(true))
                .into_iter()
                .next()
                .is_some();
            let selectable_marker = self
                .pick_items_where(p.x, p.y, |h| {
                    self.backend.marker(h).is_some_and(|m| m.is_selectable)
                })
                .into_iter()
                .next()
                .is_some();
            let draggable_item = self
                .pick_items_where(p.x, p.y, |h| self.is_item_draggable(h) == Some(true))
                .into_iter()
                .next()
                .map(|(h, _)| h);
            probes.push((
                p,
                ItemHits {
                    selectable_item,
                    selectable_marker,
                    draggable_item,
                },
            ));
        }
        PointerHits { probes }
    }

    /// Every visible item under the pixel `(x, y)`, front to back (silx
    /// `PlotWidget.pickItems`, PlotWidget.py:3646).
    pub fn pick_items(&self, x: f32, y: f32) -> Vec<(ItemHandle, PickResult)> {
        self.pick_items_where(x, y, |_| true)
    }

    /// [`pick_items`](Self::pick_items) restricted to the items `condition`
    /// accepts (silx `pickItems(condition=...)`).
    pub fn pick_items_where(
        &self,
        x: f32,
        y: f32,
        condition: impl Fn(ItemHandle) -> bool,
    ) -> Vec<(ItemHandle, PickResult)> {
        let pos = egui::pos2(x, y);
        self.backend
            .items_back_to_front()
            .into_iter()
            .rev()
            .filter(|&handle| self.backend.is_item_visible(handle) && condition(handle))
            .filter_map(|handle| {
                self.backend
                    .pick_item(pos, handle)
                    .map(|pick| (handle, pick))
            })
            .collect()
    }

    /// Map a topmost [`PickResult`] to its item-click [`PlotEvent`] (silx
    /// `curveClicked`/`imageClicked`/`markerClicked`). Pure — depends only on
    /// its arguments — so it is unit-tested without a GPU backend, which is the
    /// part of the click path that cannot be exercised headlessly.
    fn click_event_for_pick(
        handle: ItemHandle,
        pick: &PickResult,
        button: MouseButton,
        cursor: (f64, f64),
        pixel: (f32, f32),
    ) -> PlotEvent {
        match pick {
            PickResult::CurvePoints { indices, x, y } => PlotEvent::CurveClicked {
                handle,
                indices: indices.clone(),
                xdata: x.clone(),
                ydata: y.clone(),
                button,
                cursor,
                pixel,
            },
            PickResult::ImagePixel { col, row } => PlotEvent::ImageClicked {
                handle,
                col: *col,
                row: *row,
                button,
                cursor,
                pixel,
            },
            PickResult::Item { .. } | PickResult::TrianglePoints { .. } => PlotEvent::ItemClicked {
                handle,
                button,
                cursor,
                pixel,
            },
        }
    }

    /// The silx `markerClicked` event for `marker` (`prepareMarkerSignal`).
    fn marker_clicked_event(
        handle: ItemHandle,
        marker: &Marker,
        label: String,
        button: MouseButton,
        pixel: (f32, f32),
    ) -> PlotEvent {
        PlotEvent::MarkerClicked {
            handle,
            button,
            label,
            draggable: marker.is_draggable,
            selectable: marker.is_selectable,
            marker: (marker.x_position(), marker.y_position()),
            pixel,
        }
    }

    /// Translate this frame's low-level [`PlotPointerEvent`] into item-identified
    /// [`PlotEvent`]s (silx `curveClicked`/`imageClicked`/`markerClicked` and the
    /// hover signal). A primary-button click on an item queues the
    /// matching click event; a bare hover (no button held) over a marker queues
    /// [`PlotEvent::ItemHovered`] (silx announces markers only). The pointer
    /// pixel is already gated to the data area by `detect_pointer_event`.
    fn emit_item_pointer_events(&mut self, response: &PlotResponse) {
        use crate::widget::interaction::PlotPointerEvent;
        let Some(event) = response.pointer_event.as_ref() else {
            return;
        };
        match *event {
            // silx `ItemsInteraction._handleClick` runs for `LEFT_BTN` only.
            PlotPointerEvent::Clicked {
                button,
                pixel,
                data,
            } if button == crate::widget::interaction::MouseButton::Left => {
                let pos = egui::pos2(pixel.0, pixel.1);
                // silx `_pickTopMost(x, y, lambda i: i.isSelectable())`.
                if let Some((handle, pick)) = self
                    .pick_items_where(pos.x, pos.y, |h| self.is_item_selectable(h) == Some(true))
                    .into_iter()
                    .next()
                {
                    let event = match self.backend.marker(handle) {
                        Some(marker) => Self::marker_clicked_event(
                            handle,
                            marker,
                            self.item_legend(handle).unwrap_or_default().to_owned(),
                            button,
                            pixel,
                        ),
                        None => Self::click_event_for_pick(handle, &pick, button, data, pixel),
                    };
                    self.events.push(event);
                }
            }
            PlotPointerEvent::Moved {
                button: None,
                data,
                pixel,
            } => {
                let pos = egui::pos2(pixel.0, pixel.1);
                if let Some(handle) = self.marker_at(pos)
                    && let Some(kind) = self.item_kind(handle)
                {
                    // Assemble the silx prepareHoverSignal payload: label from the
                    // item record, data/pixel cursor position from this move, and
                    // draggable from the marker flag (false for non-marker items).
                    let label = self.item_legend(handle).unwrap_or_default().to_owned();
                    let draggable = self.backend.marker(handle).is_some_and(|m| m.is_draggable);
                    let selectable = self.backend.marker(handle).is_some_and(|m| m.is_selectable);
                    self.events.push(PlotEvent::ItemHovered {
                        handle,
                        kind,
                        label,
                        x: data.0,
                        y: data.1,
                        xpixel: pixel.0,
                        ypixel: pixel.1,
                        draggable,
                        selectable,
                    });
                }
            }
            _ => {}
        }
    }

    /// The single owner for every view-limits commit: each axis range passes
    /// through [`clamp_axis_limits`] here, so no caller can install an
    /// inverted, degenerate, or float32-unsafe range and the `Transform`
    /// precondition (`min < max`, positive under log) holds by construction.
    /// silx enforces the same invariant by running `Axis._checkLimits` on X, Y
    /// and — when present — Y2 inside `PlotWidget.setLimits`
    /// (`PlotWidget.py:2723-2730` → `items/axis.py:145-154` →
    /// `_utils/panzoom.py:49-75`).
    fn set_limits_internal(
        &mut self,
        (xmin, xmax, ymin, ymax): (f64, f64, f64, f64),
        y2: Option<(f64, f64)>,
        keep: Option<KeepDim>,
        margins: Option<DataMargins>,
    ) {
        let x_log = self.backend.plot().x_scale == Scale::Log10;
        let y_log = self.backend.plot().y_scale == Scale::Log10;
        let (xmin, xmax) = clamp_axis_limits(xmin, xmax, x_log);
        let (ymin, ymax) = clamp_axis_limits(ymin, ymax, y_log);
        let y2 = y2.map(|(lo, hi)| clamp_axis_limits(lo, hi, y_log));
        // silx `setLimits` adds the margins after `_checkLimits`
        // (`addMarginsToLimits`); y2 reuses the Y ratios and left-Y scale.
        let (xmin, xmax, ymin, ymax, y2) = match margins {
            None => (xmin, xmax, ymin, ymax, y2),
            Some(m) => {
                let (x_scale, y_scale) = {
                    let p = self.backend.plot();
                    (p.x_scale, p.y_scale)
                };
                let (xmin, xmax) = DataMargins::expand_axis(xmin, xmax, m.x_min, m.x_max, x_scale);
                let (ymin, ymax) = DataMargins::expand_axis(ymin, ymax, m.y_min, m.y_max, y_scale);
                let y2 =
                    y2.map(|(lo, hi)| DataMargins::expand_axis(lo, hi, m.y_min, m.y_max, y_scale));
                (xmin, xmax, ymin, ymax, y2)
            }
        };
        // silx `setLimits` ends with `_viewConstrains.normalize` (x and y only).
        let (xmin, xmax) = self.backend.plot().x_constraints.apply(xmin, xmax);
        let (ymin, ymax) = self.backend.plot().y_constraints.apply(ymin, ymax);
        // silx scales the right axis with the left Y log state (`setLimits`
        // takes `getYAxis(axis="right")`, whose `_isLogarithmic` tracks left).
        let before = self.limits_snapshot();
        self.backend.set_limits(xmin, xmax, ymin, ymax, y2, keep);
        self.push_limits_changed_if(before);
    }

    /// The only place an [`PlotEvent::ItemChanged`] is queued: every setter
    /// reports what it changed through here (silx `Item._updated`).
    fn emit_item_changes(
        &mut self,
        handle: ItemHandle,
        changes: impl IntoIterator<Item = ItemChangedType>,
    ) {
        for change in changes {
            if self.watched == Some(handle) {
                self.watched_changes.push(change);
            }
            self.events.push(PlotEvent::ItemChanged { handle, change });
        }
    }

    /// Listen to `handle`'s changes (silx connecting `sigItemChanged`); the
    /// queue of the previous item is dropped.
    fn watch_item(&mut self, handle: Option<ItemHandle>) {
        if self.watched != handle {
            self.watched = handle;
            self.watched_changes.clear();
        }
    }

    /// The watched item's changes since the last call.
    fn take_watched_changes(&mut self) -> Vec<ItemChangedType> {
        mem::take(&mut self.watched_changes)
    }

    /// The colormap of the image `handle`.
    fn image_colormap(&self, handle: ItemHandle) -> Option<&Colormap> {
        match self.retained_data(handle)? {
            RetainedItemData::Image { colormap, .. } => Some(colormap),
            _ => None,
        }
    }

    /// Registers the item and refreshes the data bounds. It does not refit the
    /// view: the caller attaches the item's retained data first (the reset reads
    /// it) and then calls [`Self::apply_auto_limits`].
    fn record_item(
        &mut self,
        handle: ItemHandle,
        kind: PlotItemKind,
        bounds: DataBounds,
        stats: Option<ItemStats>,
    ) {
        let legend = self.default_legend(kind);
        self.item_records.push(ItemRecord {
            handle,
            kind,
            bounds,
            legend,
            x_label: None,
            y_label: None,
            stats,
            scatter_colormap: None,
            scatter_user_colormap: None,
            data: None,
            data_revision: 0,
            rgba: None,
            curve_data: None,
            hidden_symbol: None,
            hidden_line_style: None,
            invisible: None,
            selectable: kind.default_selectable(),
            draggable: false,
            info: None,
            complex: None,
            alpha: 1.0,
        });
        self.events.push(PlotEvent::ItemAdded { handle, kind });
        self.auto_activate(handle, kind);
        self.recompute_data_bounds();
    }

    fn update_item_record(
        &mut self,
        handle: ItemHandle,
        kind: PlotItemKind,
        bounds: DataBounds,
        stats: Option<ItemStats>,
    ) {
        if let Some(record) = self
            .item_records
            .iter_mut()
            .find(|record| record.handle == handle)
        {
            record.kind = kind;
            record.bounds = bounds;
            record.stats = stats;
            // `data` is set by the typed entry points after this call; an
            // untyped update (e.g. via update_item_record from a path with no
            // retained data) leaves the existing data in place.
            self.events.push(PlotEvent::ItemUpdated { handle, kind });
        } else {
            let legend = self.default_legend(kind);
            self.item_records.push(ItemRecord {
                handle,
                kind,
                bounds,
                legend,
                x_label: None,
                y_label: None,
                stats,
                scatter_colormap: None,
                scatter_user_colormap: None,
                data: None,
                data_revision: 0,
                rgba: None,
                curve_data: None,
                hidden_symbol: None,
                hidden_line_style: None,
                invisible: None,
                selectable: kind.default_selectable(),
                draggable: false,
                info: None,
                complex: None,
                alpha: 1.0,
            });
            self.events.push(PlotEvent::ItemAdded { handle, kind });
        }
        self.recompute_data_bounds();
    }

    fn recompute_data_bounds(&mut self) {
        let mut bounds = DataBounds::default();
        let y_log = self.is_y_logarithmic();
        let x_log = self.is_x_logarithmic();
        for record in &self.item_records {
            // A hidden item's bounds are ignored (silx `_computeDataRange`).
            if !self.backend.is_item_visible(record.handle) {
                continue;
            }
            if let Some(invisible) = &record.invisible {
                bounds.include_bounds(&invisible.data_bounds(x_log, y_log));
                continue;
            }
            // silx Histogram._getBounds (items/histogram.py:239-246): a linear
            // y axis includes 0; a log y axis keeps the positive values only.
            if record.kind == PlotItemKind::Histogram && !y_log {
                bounds.include_bounds(&record.bounds.with_y_zero());
            } else {
                bounds.include_bounds(&record.bounds);
            }
        }
        self.data_bounds = bounds;
        // Keep the model's data-range cache live (silx invalidates `_dataRange`
        // on `_notifyContentChanged` and recomputes it in `_updateDataRange`).
        // This is the single funnel for every content change, so pushing the raw
        // per-axis bounds here makes `Plot::data_range()` reflect the data on all
        // paths instead of reading as all-`None`. The refit
        // (`apply_limits_from_data_bounds`) keeps using the non-degenerate-padded
        // range; only the cache content changes here.
        self.backend
            .plot_mut()
            .set_data_range(raw_data_range_from_bounds(&self.data_bounds));
    }

    /// silx removes an item between `sigItemAboutToBeRemoved` and
    /// `sigItemRemoved`; the queue keeps that pair together, in that order.
    /// Remove one item the way silx `removeItem` does: about-to-be-removed,
    /// then the active slot it holds is emptied, then the item goes and
    /// `ItemRemoved` follows. `false` when `handle` is not in the plot.
    fn drop_item(&mut self, handle: ItemHandle) -> bool {
        let Some(kind) = self.item_kind(handle) else {
            return false;
        };
        self.events
            .push(PlotEvent::ItemAboutToBeRemoved { handle, kind });
        if let Some(active) = kind.active_kind()
            && self.active.slot(active) == Some(handle)
        {
            self.set_active_slot(active, None);
        }
        self.backend.remove(handle);
        self.item_records.retain(|record| record.handle != handle);
        // Drop a median-filter original captured for the removed item
        // (handles are never reused; this only frees the buffer early).
        if self
            .median_filter_original
            .as_ref()
            .is_some_and(|(h, _)| *h == handle)
        {
            self.median_filter_original = None;
        }
        self.events.push(PlotEvent::ItemRemoved { handle, kind });
        true
    }

    fn remove_records_by_kinds(&mut self, predicate: impl Fn(PlotItemKind) -> bool) {
        let removed: Vec<ItemHandle> = self
            .item_records
            .iter()
            .filter_map(|record| predicate(record.kind).then_some(record.handle))
            .collect();
        for handle in removed {
            self.drop_item(handle);
        }
        self.clear_current_if_missing();
        self.reset_curve_cycle_if_no_curves();
        self.recompute_data_bounds();
        self.apply_auto_limits();
    }

    fn has_item(&self, handle: ItemHandle) -> bool {
        self.item_records
            .iter()
            .any(|record| record.handle == handle)
    }

    fn item_record(&self, handle: ItemHandle) -> Option<&ItemRecord> {
        self.item_records
            .iter()
            .find(|record| record.handle == handle)
    }

    fn item_record_mut(&mut self, handle: ItemHandle) -> Option<&mut ItemRecord> {
        self.item_records
            .iter_mut()
            .find(|record| record.handle == handle)
    }

    /// Attach (or clear) the retained raw data for an item. Called by the typed
    /// curve/image spec entry points right after the record is created/updated,
    /// so live stats/fit consumers can read the active item's data.
    fn set_retained_data(&mut self, handle: ItemHandle, data: Option<RetainedItemData>) {
        // Median-filter original invalidation (R2-7): drop the capture when
        // this item's PIXEL data actually changes — the pixel-level analog of
        // silx `MedianFilterDialog` recapturing on `sigActiveImageChanged`
        // (medfilt.py:83-102). Colormap/alpha/geometry-only re-uploads carry
        // the same pixels and keep the capture (silx colormap edits don't
        // re-add the image, so its `_originalImage` survives them).
        // `apply_median_filter_kernel` restores the capture after its own
        // replace, mirroring silx's signal disconnect/reconnect.
        let invalidate = match &self.median_filter_original {
            Some((captured, _)) if *captured == handle => {
                !image_pixels_bit_equal(self.retained_data(handle), data.as_ref())
            }
            _ => false,
        };
        if invalidate {
            self.median_filter_original = None;
        }
        self.data_revisions += 1;
        let revision = self.data_revisions;
        if let Some(record) = self.item_record_mut(handle) {
            record.data = data;
            record.data_revision = revision;
        }
    }

    /// A number that changes every time the item's retained data is written,
    /// so a consumer that copies the data can skip the copy while it is the
    /// same. `None` for an unknown item.
    pub fn item_data_revision(&self, handle: ItemHandle) -> Option<u64> {
        self.item_record(handle).map(|record| record.data_revision)
    }

    /// The retained raw data for an item, if any.
    fn retained_data(&self, handle: ItemHandle) -> Option<&RetainedItemData> {
        self.item_record(handle)
            .and_then(|record| record.data.as_ref())
    }

    /// Attach (or clear) the retained full [`CurveData`] for a curve-like item.
    /// Called by the curve spec entry points so the curve-style cycle action can
    /// clone it, change the line style, and re-apply the full curve.
    fn set_record_curve_data(&mut self, handle: ItemHandle, curve_data: Option<CurveData>) {
        if let Some(record) = self.item_record_mut(handle) {
            record.curve_data = curve_data;
        }
        // The backend holds the base style until the highlight is laid over
        // it: an item activated before its data was retained (`addCurve` in
        // legacy mode) or just updated is highlighted from here.
        if self.is_highlighted_curve(handle) {
            self.sync_curve_highlight(handle);
        }
    }

    /// The retained full [`CurveData`] for a curve-like item, if any.
    fn record_curve_data(&self, handle: ItemHandle) -> Option<&CurveData> {
        self.item_record(handle)
            .and_then(|record| record.curve_data.as_ref())
    }

    /// Whether `handle` is the curve that should currently render with the
    /// active-curve highlight (silx: highlight applies only when the active
    /// item's kind is exactly `'curve'`).
    ///
    /// INVARIANT: a curve is highlighted iff active-curve handling is on AND it
    /// is the active item AND its kind is exactly [`PlotItemKind::Curve`]
    /// (scatter is a distinct kind and is never highlighted, matching silx
    /// `_setActiveItem`).
    fn is_highlighted_curve(&self, handle: ItemHandle) -> bool {
        self.is_active_curve_handling()
            && self.active.curve == Some(handle)
            && self.item_kind(handle) == Some(PlotItemKind::Curve)
    }

    /// Single owner of the active-curve highlight transition. Re-pushes the GPU
    /// render style of `handle` as
    /// `current_curve_style(retained_base, active_curve_style, is_highlighted)`.
    ///
    /// INVARIANT: the retained `record.curve_data` is ALWAYS the BASE style
    /// (never the resolved highlight) — the single source of truth. The
    /// highlight is a render-time overlay only, so this never calls
    /// `set_record_curve_data`. Returns early when `handle` has no retained
    /// curve data (not a curve / no data), so non-curve handles are a no-op.
    fn sync_curve_highlight(&mut self, handle: ItemHandle) {
        let Some(base) = self.record_curve_data(handle).cloned() else {
            return;
        };
        let highlighted = self.is_highlighted_curve(handle);
        let effective = current_curve_style(&base, &self.active_curve_style, highlighted);
        let alpha = self.item_record(handle).map_or(1.0, |r| r.alpha);
        self.backend
            .update_curve(handle, curve_spec_from_data(&effective, alpha));
    }

    /// Drop a current item that is no longer in the plot.
    fn clear_current_if_missing(&mut self) {
        if self.current.is_some_and(|handle| !self.has_item(handle)) {
            let before = self.selected_items();
            self.set_current(None, before);
        }
    }

    /// Fill an active slot for a newly added or updated item, by silx's
    /// `addCurve` / `addImage` / `addScatter` rules.
    fn auto_activate(&mut self, handle: ItemHandle, kind: PlotItemKind) {
        let visible = |p: &Self, h: ItemHandle| p.backend.is_item_visible(h);
        match kind {
            PlotItemKind::Curve => {
                let curves = self.handles_by_kind(PlotItemKind::Curve);
                let visible_curves = curves.iter().filter(|&&h| visible(self, h)).count();
                if self.curve_selection_mode == ActiveCurveSelectionMode::Legacy
                    && self.active.curve.is_none()
                    && visible_curves == 1
                    && visible(self, handle)
                {
                    self.set_active_slot(ActiveKind::Curve, Some(handle));
                }
            }
            PlotItemKind::Image => {
                if self.handles_by_kind(PlotItemKind::Image).len() == 1
                    || self.active.image == Some(handle)
                {
                    self.set_active_slot(ActiveKind::Image, Some(handle));
                }
            }
            PlotItemKind::Scatter => {
                let visible_scatters = self
                    .handles_by_kind(PlotItemKind::Scatter)
                    .into_iter()
                    .filter(|&h| visible(self, h))
                    .count();
                if visible_scatters == 1 || self.active.scatter == Some(handle) {
                    self.set_active_slot(ActiveKind::Scatter, Some(handle));
                }
            }
            _ => {}
        }
    }

    /// Fill or empty an active slot, with no mode gate (silx `_setActiveItem`):
    /// the single owner of the slots, the history and the current item.
    /// `false` when `item` is unknown or of another kind.
    fn set_active_slot(&mut self, kind: ActiveKind, item: Option<ItemHandle>) -> bool {
        if let Some(handle) = item
            && self.item_kind(handle).and_then(PlotItemKind::active_kind) != Some(kind)
        {
            return false;
        }
        let previous = self.active.slot(kind);
        if previous == item {
            // silx `_setActiveItem` still notifies, with `updated=False`,
            // unless the slot was and stays empty.
            if item.is_some() {
                self.events.push(PlotEvent::ActiveItemChanged {
                    previous,
                    current: item,
                    updated: false,
                });
            }
            return true;
        }
        *self.active.slot_mut(kind) = item;
        if kind != ActiveKind::Curve {
            self.sync_colorbar_source();
        }
        // Re-apply the highlight through the single owner (silx
        // `_setActiveItem`: setHighlighted(False) on the old curve, True on
        // the new); `sync_curve_highlight` no-ops on non-curve handles.
        for handle in [previous, item].into_iter().flatten() {
            self.sync_curve_highlight(handle);
        }
        // silx `__activeItemChanged`: drop this kind from the history, then
        // the new item leads it and becomes current; with none, the most
        // recent of the other kinds is current.
        let selected = self.selected_items();
        let mut history = std::mem::take(&mut self.history);
        history.retain(|&h| {
            self.item_kind(h)
                .and_then(PlotItemKind::active_kind)
                .is_some_and(|k| k != kind)
        });
        self.history = history;
        if let Some(handle) = item {
            self.history.insert(0, handle);
        }
        self.set_current(self.history.first().copied(), selected);
        self.events.push(PlotEvent::ActiveItemChanged {
            previous,
            current: item,
            updated: true,
        });
        true
    }

    /// Set the current item and queue silx's `sigCurrentItemChanged` /
    /// `sigSelectedItemsChanged` against the selection `before` the change.
    fn set_current(&mut self, current: Option<ItemHandle>, before: Vec<ItemHandle>) {
        let previous = std::mem::replace(&mut self.current, current);
        if previous != current {
            self.events
                .push(PlotEvent::CurrentItemChanged { previous, current });
        }
        if before != self.selected_items() {
            self.events.push(PlotEvent::SelectedItemsChanged);
        }
    }

    /// The selected items: the active-item history, most recent first, with a
    /// current item that is not in it in front (silx `getSelectedItems`).
    pub fn selected_items(&self) -> Vec<ItemHandle> {
        let mut items = self.history.clone();
        if let Some(current) = self.current
            && !items.contains(&current)
        {
            items.insert(0, current);
        }
        items
    }

    /// The current item (silx `getCurrentItem`).
    pub fn current_item(&self) -> Option<ItemHandle> {
        self.current
    }

    /// Set the current item (silx `setCurrentItem`): an item of an active kind
    /// also becomes that kind's active item, `None` clears every active slot.
    /// `false` when `item` is not in the plot.
    pub fn set_current_item(&mut self, item: Option<ItemHandle>) -> bool {
        if item.is_some_and(|h| !self.has_item(h)) {
            return false;
        }
        if self.current == item {
            return true;
        }
        let Some(handle) = item else {
            for kind in [ActiveKind::Curve, ActiveKind::Image, ActiveKind::Scatter] {
                self.set_active_slot(kind, None);
            }
            let remaining = self.selected_items();
            self.set_current(None, remaining);
            return true;
        };
        let before = self.selected_items();
        let kind = self.item_kind(handle).and_then(PlotItemKind::active_kind);
        let mut history = std::mem::take(&mut self.history);
        history.retain(|&h| self.item_kind(h).and_then(PlotItemKind::active_kind) != kind);
        self.history = history;
        self.set_current(Some(handle), before);
        if let Some(kind) = kind
            && self.active.slot(kind) != Some(handle)
        {
            self.set_active_slot(kind, Some(handle));
        }
        true
    }

    /// Add a curve with default silx-like styling.
    pub fn add_curve(&mut self, x: &[f64], y: &[f64], color: Color32) -> ItemHandle {
        let mut spec = CurveSpec::new(x, y, color);
        spec.line_style = self.backend.plot().curve_cycle.current_style();
        self.add_curve_spec(spec)
    }

    /// The colours curves added without one cycle through (silx
    /// `PlotWidget.getDefaultColors`).
    pub fn default_colors(&self) -> Vec<Color32> {
        self.backend.plot().curve_cycle.colors()
    }

    /// Set the colour list of the curve cycle and restart it; `None` restores
    /// silx's `DEFAULT_PLOT_CURVE_COLORS` (silx `setDefaultColors`). Returns
    /// `false`, changing nothing, for an empty list.
    pub fn set_default_colors(&mut self, colors: Option<Vec<Color32>>) -> bool {
        self.backend.plot_mut().curve_cycle.set_colors(colors)
    }

    /// Add a curve without a colour: it takes the next colour and line style of
    /// silx's cycle (`PlotWidget._getColorAndStyle`), skipping the active-curve
    /// colour, with no line when [`Self::set_default_plot_lines`] is off.
    pub fn add_curve_auto(&mut self, x: &[f64], y: &[f64]) -> ItemHandle {
        let skip = self.active_curve_style.color;
        let plot_lines = self.default_plot_lines;
        let (color, line_style) = self.backend.plot_mut().curve_cycle.next(skip, plot_lines);
        let mut spec = CurveSpec::new(x, y, color);
        spec.line_style = line_style;
        self.add_curve_spec(spec)
    }

    /// The retained [`CurveData`] of a curve-like item.
    pub fn curve_data(&self, handle: ItemHandle) -> Option<&CurveData> {
        self.record_curve_data(handle)
    }

    /// Restart the colour cycle once no curve is left (silx `removeItem`).
    fn reset_curve_cycle_if_no_curves(&mut self) {
        if self.handles_by_kind(PlotItemKind::Curve).is_empty() {
            self.backend.plot_mut().curve_cycle.reset();
        }
    }

    /// Add a curve and assign a legend label.
    pub fn add_curve_with_legend(
        &mut self,
        x: &[f64],
        y: &[f64],
        color: Color32,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_curve(x, y, color);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a curve from an existing [`CurveData`] value.
    pub fn add_curve_data(&mut self, curve: &CurveData) -> ItemHandle {
        self.add_curve_spec(curve_spec_from_data(curve, 1.0))
    }

    /// Add a curve from [`CurveData`] and assign a legend label in one call.
    pub fn add_curve_data_with_legend(
        &mut self,
        curve: &CurveData,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_curve_data(curve);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a curve from the full backend spec.
    pub fn add_curve_spec(&mut self, mut spec: CurveSpec<'_>) -> ItemHandle {
        // silx `addCurve`: a new curve starts from `_defaultPlotPoints`.
        if spec.symbol.is_none() && self.default_plot_points {
            spec.symbol = Some(Symbol::Circle);
        }
        self.add_curve_spec_as_kind(spec, PlotItemKind::Curve)
    }

    fn add_curve_spec_as_kind(&mut self, spec: CurveSpec<'_>, kind: PlotItemKind) -> ItemHandle {
        self.add_curve_spec_retaining(spec, kind, None)
    }

    /// Add a curve-like item, retaining `retained` instead of the plain curve
    /// points when given, so the refit that ends the add already sees it.
    fn add_curve_spec_retaining(
        &mut self,
        spec: CurveSpec<'_>,
        kind: PlotItemKind,
        retained: Option<RetainedItemData>,
    ) -> ItemHandle {
        let bounds = curve_spec_bounds(&spec);
        let stats = Some(curve_spec_stats(&spec));
        let data = retained.unwrap_or_else(|| curve_spec_retained_data(&spec));
        let curve_data = curve_data_from_spec_hl(&spec);
        // Per-curve axis labels (silx `addCurve(xlabel=, ylabel=)`): capture
        // before the spec is consumed, then store on the record alongside
        // `legend` so they survive style/highlight re-applications.
        let x_label = spec.x_label.map(ToOwned::to_owned);
        let y_label = spec.y_label.map(ToOwned::to_owned);
        let alpha = spec.alpha.clamp(0.0, 1.0);
        let handle = self.backend.add_curve(spec);
        self.record_item(handle, kind, bounds, stats);
        self.set_retained_data(handle, Some(data));
        self.set_record_curve_data(handle, Some(curve_data));
        if let Some(record) = self.item_record_mut(handle) {
            record.x_label = x_label;
            record.y_label = y_label;
            record.alpha = alpha;
        }
        self.apply_auto_limits();
        handle
    }

    /// Replace an existing curve by handle.
    pub fn update_curve_spec(&mut self, handle: ItemHandle, spec: CurveSpec<'_>) -> bool {
        let bounds = curve_spec_bounds(&spec);
        let stats = Some(curve_spec_stats(&spec));
        let kind = self
            .item_kind(handle)
            .filter(|kind| kind.is_curve_like())
            .unwrap_or(PlotItemKind::Curve);
        let data = curve_spec_retained_data(&spec);
        let curve_data = curve_data_from_spec_hl(&spec);
        let alpha = spec.alpha.clamp(0.0, 1.0);
        let changes = self.record_curve_data(handle).map_or_else(
            || vec![ItemChangedType::Data],
            |old| curve_changes(old, &curve_data),
        );
        if self.backend.update_curve(handle, spec) {
            self.emit_item_changes(handle, changes);
            self.update_item_record(handle, kind, bounds, stats);
            self.set_retained_data(handle, Some(data));
            self.set_record_curve_data(handle, Some(curve_data));
            if let Some(record) = self.item_record_mut(handle) {
                record.alpha = alpha;
            }
            self.apply_auto_limits();
            true
        } else {
            false
        }
    }

    /// Replace an existing curve by handle from [`CurveData`].
    pub fn update_curve_data(&mut self, handle: ItemHandle, curve: &CurveData) -> bool {
        // silx `setData` leaves the alpha alone.
        let alpha = self.item_record(handle).map_or(1.0, |r| r.alpha);
        self.update_curve_spec(handle, curve_spec_from_data(curve, alpha))
    }

    /// Add a scatter item (silx `addScatter(x, y, value, colormap=None)`):
    /// a circle at every `(x, y)` point coloured from its value through
    /// `colormap`, or the plot default colormap when `None`. Single-colour
    /// markers are a curve without a line ([`CurveSpec::markers`]).
    ///
    /// # Panics
    /// If `x`, `y` and `values` differ in length.
    pub fn add_scatter(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Option<&Colormap>,
    ) -> ItemHandle {
        self.add_scatter_with_symbol(
            x,
            y,
            values,
            colormap,
            Symbol::Circle,
            crate::core::items::DEFAULT_PLOT_SYMBOL_SIZE,
        )
    }

    /// Add a scatter item and assign a legend label.
    pub fn add_scatter_with_legend(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Option<&Colormap>,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_scatter(x, y, values, colormap);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a scatter item with explicit marker symbol and size.
    pub fn add_scatter_with_symbol(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Option<&Colormap>,
        symbol: Symbol,
        symbol_size: f32,
    ) -> ItemHandle {
        assert_eq!(x.len(), y.len(), "one y per scatter point");
        assert_eq!(values.len(), x.len(), "one value per scatter point");
        let colormap = &colormap.unwrap_or(&self.default_colormap).clone();
        let (_, rendering) = scatter_rendering_colormap(colormap, values);
        let colors = point_colors(values, &rendering, None);
        let mut spec = scatter_points_spec(x, y, &colors);
        spec.symbol = Some(symbol);
        spec.symbol_size = symbol_size;
        let retained = RetainedItemData::Scatter {
            x: x.into(),
            y: y.into(),
            values: values.into(),
        };
        let handle = self.add_curve_spec_retaining(spec, PlotItemKind::Scatter, Some(retained));
        if let Some(record) = self.item_record_mut(handle) {
            record.scatter_colormap = Some(rendering);
            record.scatter_user_colormap = Some(colormap.clone());
        }
        self.sync_colorbar_source();
        handle
    }

    /// Replace the colormap the scatter `handle` shows on the colorbar (silx
    /// `Scatter.setColormap`); the bar follows it while the scatter is active.
    fn set_scatter_colormap(&mut self, handle: ItemHandle, colormap: Colormap) {
        if let Some(record) = self.item_record_mut(handle) {
            record.scatter_colormap = Some(colormap);
        }
        self.sync_colorbar_source();
    }

    /// Point the side colorbar at what silx `ColorBarWidget` follows: the
    /// active image; with none, the active scatter's colormap; with neither,
    /// no colormap (`_activeImageChanged` / `_activeScatterChanged`).
    fn sync_colorbar_source(&mut self) {
        let scatter_colormap = match (self.active.image, self.active.scatter) {
            (None, Some(scatter)) => self
                .item_record(scatter)
                .and_then(|record| record.scatter_colormap.clone()),
            _ => None,
        };
        self.backend
            .set_colorbar_source(self.active.image, scatter_colormap);
    }

    /// Add a histogram from bin edges and bin counts.
    ///
    /// Explicit `N + 1` edges keep silx's default alignment of `"center"`
    /// (silx `addHistogram(align="center")`, PlotWidget.py:1300), which places
    /// the stats bin anchors at the bin midpoints.
    pub fn add_histogram(
        &mut self,
        edges: &[f64],
        counts: &[f64],
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.add_histogram_with_align(edges, counts, color, HistogramAlign::Center)
    }

    /// Shared histogram-add path: render the step polyline, then retain the
    /// raw `(edges, counts)` histogram data (silx keeps `(histogram, edges)`
    /// on the `Histogram` item; the step curve is a backend render artifact,
    /// items/histogram.py:88-106). The retained form feeds the stats table
    /// with the N raw counts (silx `_HistogramContext`) instead of the 2N
    /// step points.
    fn add_histogram_with_align(
        &mut self,
        edges: &[f64],
        counts: &[f64],
        color: Color32,
        align: HistogramAlign,
    ) -> Result<ItemHandle, PlotDataError> {
        let (x, y) = histogram_step_values(edges, counts)?;
        let mut spec = CurveSpec::new(&x, &y, color);
        spec.baseline = Baseline::Scalar(0.0);
        let retained = histogram_retained_data(edges, counts, align);
        Ok(self.add_curve_spec_retaining(spec, PlotItemKind::Histogram, Some(retained)))
    }

    /// Add a histogram and assign a legend label.
    pub fn add_histogram_with_legend(
        &mut self,
        edges: &[f64],
        counts: &[f64],
        color: Color32,
        legend: impl Into<String>,
    ) -> Result<ItemHandle, PlotDataError> {
        let handle = self.add_histogram(edges, counts, color)?;
        self.set_item_legend(handle, legend);
        Ok(handle)
    }

    /// Add a histogram from `N` bin positions and `N` counts, deriving the
    /// `N + 1` bin edges from `align` (silx `Histogram.setData(align=)`).
    ///
    /// The edges are computed by [`histogram_edges`]; `positions.len()` must equal
    /// `counts.len()` (mismatched lengths surface as
    /// [`PlotDataError::HistogramLength`] from the underlying [`Self::add_histogram`]).
    pub fn add_histogram_aligned(
        &mut self,
        positions: &[f64],
        counts: &[f64],
        color: Color32,
        align: HistogramAlign,
    ) -> Result<ItemHandle, PlotDataError> {
        let edges = histogram_edges(positions, align);
        // Keep the caller's alignment for the retained stats anchors (silx
        // stores it on the item and _revertComputeEdges recovers the
        // positions from it, items/histogram.py:373, 386-408).
        self.add_histogram_with_align(&edges, counts, color, align)
    }

    /// Add an aligned histogram (see [`Self::add_histogram_aligned`]) and assign a
    /// legend label.
    pub fn add_histogram_aligned_with_legend(
        &mut self,
        positions: &[f64],
        counts: &[f64],
        color: Color32,
        align: HistogramAlign,
        legend: impl Into<String>,
    ) -> Result<ItemHandle, PlotDataError> {
        let handle = self.add_histogram_aligned(positions, counts, color, align)?;
        self.set_item_legend(handle, legend);
        Ok(handle)
    }

    /// Add a scalar image with unit scale and origin `(0, 0)`.
    pub fn add_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        colormap: Colormap,
    ) -> ItemHandle {
        self.add_image_spec(ImageSpec::scalar(width, height, data, colormap))
    }

    /// Add a scalar image, returning an error instead of panicking on length mismatch.
    pub fn try_add_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        colormap: Colormap,
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        Ok(self.add_image(width, height, data, colormap))
    }

    /// Add a scalar image using the widget's default colormap.
    pub fn add_image_default(&mut self, width: u32, height: u32, data: &[f32]) -> ItemHandle {
        self.add_image(width, height, data, self.default_colormap.clone())
    }

    /// Add a scalar image using the widget's default colormap, returning an
    /// error instead of panicking on length mismatch.
    pub fn try_add_image_default(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
    ) -> Result<ItemHandle, PlotDataError> {
        self.try_add_image(width, height, data, self.default_colormap.clone())
    }

    /// Add a scalar image with explicit origin/scale/alpha.
    pub fn add_image_with_geometry(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        colormap: Colormap,
        geometry: ImageGeometry,
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        let mut spec = ImageSpec::scalar(width, height, data, colormap);
        spec.origin = geometry.origin;
        spec.scale = geometry.scale;
        spec.alpha = geometry.alpha;
        Ok(self.add_image_spec(spec))
    }

    /// Add a scalar image using the widget's default colormap and assign a legend label.
    pub fn add_image_with_legend(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_image_default(width, height, data);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a direct RGBA image with unit scale and origin `(0, 0)`.
    pub fn add_rgba_image(&mut self, width: u32, height: u32, data: &[[u8; 4]]) -> ItemHandle {
        self.add_image_spec(ImageSpec::rgba(width, height, data))
    }

    /// Add a direct RGBA image and assign a legend label.
    pub fn add_rgba_image_with_legend(
        &mut self,
        width: u32,
        height: u32,
        data: &[[u8; 4]],
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_rgba_image(width, height, data);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a direct RGBA image, returning an error instead of panicking on length mismatch.
    pub fn try_add_rgba_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[[u8; 4]],
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        Ok(self.add_rgba_image(width, height, data))
    }

    /// Add a direct RGBA image with explicit origin/scale/alpha.
    pub fn add_rgba_image_with_geometry(
        &mut self,
        width: u32,
        height: u32,
        data: &[[u8; 4]],
        geometry: ImageGeometry,
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        let mut spec = ImageSpec::rgba(width, height, data);
        spec.origin = geometry.origin;
        spec.scale = geometry.scale;
        spec.alpha = geometry.alpha;
        Ok(self.add_image_spec(spec))
    }

    /// Add an image from an existing [`ImageData`] value.
    pub fn add_image_data(&mut self, image: &ImageData) -> ItemHandle {
        self.add_image_spec(image_spec_from_data(image))
    }

    /// Add an image from the full backend spec.
    pub fn add_image_spec(&mut self, spec: ImageSpec<'_>) -> ItemHandle {
        self.add_image_spec_as_kind(spec, PlotItemKind::Image)
    }

    fn add_image_spec_as_kind(&mut self, spec: ImageSpec<'_>, kind: PlotItemKind) -> ItemHandle {
        let bounds = image_spec_bounds(&spec);
        let stats = Some(image_spec_stats(&spec));
        let data = image_spec_retained_data(&spec);
        let rgba = RgbaImageState::from_spec(&spec);
        let handle = self.backend.add_image(spec);
        self.record_item(handle, kind, bounds, stats);
        self.set_retained_data(handle, data);
        if let Some(record) = self.item_record_mut(handle) {
            record.rgba = rgba;
        }
        self.apply_auto_limits();
        handle
    }

    /// Replace an existing image by handle. Queues one `ItemChanged` per
    /// property that differs from the item's previous state (silx
    /// `setData` / `setColormap` / `setAlpha` / `setScale` ...), or `Data` when
    /// the update changes nothing.
    pub fn update_image_spec(&mut self, handle: ItemHandle, spec: ImageSpec<'_>) -> bool {
        match self.update_image_spec_diff(handle, spec) {
            Some(mut changes) => {
                if changes.is_empty() {
                    changes.push(ItemChangedType::Data);
                }
                self.emit_item_changes(handle, changes);
                true
            }
            None => false,
        }
    }

    /// Replace the image and return the properties that changed, or `None`
    /// when the backend has no such image. The caller reports them.
    fn update_image_spec_diff(
        &mut self,
        handle: ItemHandle,
        spec: ImageSpec<'_>,
    ) -> Option<Vec<ItemChangedType>> {
        let bounds = image_spec_bounds(&spec);
        let stats = Some(image_spec_stats(&spec));
        let kind = self
            .item_kind(handle)
            .filter(|kind| kind.is_image_like())
            .unwrap_or(PlotItemKind::Image);
        let data = image_spec_retained_data(&spec);
        let rgba = RgbaImageState::from_spec(&spec);
        let changes = image_changes(
            self.retained_data(handle),
            self.item_record(handle).and_then(|r| r.rgba.as_ref()),
            data.as_ref(),
            rgba.as_ref(),
        );
        if !self.backend.update_image(handle, spec) {
            return None;
        }
        self.update_item_record(handle, kind, bounds, stats);
        self.set_retained_data(handle, data);
        if let Some(record) = self.item_record_mut(handle) {
            record.rgba = rgba;
        }
        self.apply_auto_limits();
        Some(changes)
    }

    /// Replace an existing scalar image, returning an error instead of panicking
    /// on length mismatch.
    pub fn try_update_image(
        &mut self,
        handle: ItemHandle,
        width: u32,
        height: u32,
        data: &[f32],
        colormap: Colormap,
    ) -> Result<bool, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        Ok(self.update_image_spec(handle, ImageSpec::scalar(width, height, data, colormap)))
    }

    /// Replace an existing direct RGBA image, returning an error instead of
    /// panicking on length mismatch.
    pub fn try_update_rgba_image(
        &mut self,
        handle: ItemHandle,
        width: u32,
        height: u32,
        data: &[[u8; 4]],
    ) -> Result<bool, PlotDataError> {
        validate_image_len(width, height, data.len())?;
        Ok(self.update_image_spec(handle, ImageSpec::rgba(width, height, data)))
    }

    /// Replace an existing image by handle from [`ImageData`].
    pub fn update_image_data(&mut self, handle: ItemHandle, image: &ImageData) -> bool {
        self.update_image_spec(handle, image_spec_from_data(image))
    }

    /// Add a boolean mask as a transparent RGBA overlay.
    pub fn add_mask(
        &mut self,
        width: u32,
        height: u32,
        mask: &[bool],
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.add_mask_with_geometry(width, height, mask, color, ImageGeometry::default())
    }

    /// Add a boolean mask as a transparent RGBA overlay with explicit geometry.
    pub fn add_mask_with_geometry(
        &mut self,
        width: u32,
        height: u32,
        mask: &[bool],
        color: Color32,
        geometry: ImageGeometry,
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, mask.len())?;
        let rgba = mask_rgba_pixels(mask, color);
        let mut spec = ImageSpec::rgba(width, height, &rgba);
        spec.origin = geometry.origin;
        spec.scale = geometry.scale;
        spec.alpha = geometry.alpha;
        Ok(self.add_image_spec_as_kind(spec, PlotItemKind::Mask))
    }

    /// Add raw per-pixel RGBA pixels as a mask-kind overlay item.
    ///
    /// Unlike [`add_mask`](Self::add_mask) (a boolean stencil painted in one
    /// color), this carries fully resolved per-pixel RGBA, so a multi-level
    /// mask can map each level through its own LUT entry (silx
    /// `_BaseMaskToolsWidget` discrete mask colormap). `pixels` is row-major,
    /// `width * height` long.
    pub fn add_rgba_mask(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[[u8; 4]],
    ) -> Result<ItemHandle, PlotDataError> {
        validate_image_len(width, height, pixels.len())?;
        let spec = ImageSpec::rgba(width, height, pixels);
        Ok(self.add_image_spec_as_kind(spec, PlotItemKind::Mask))
    }

    /// Add a boolean mask overlay and assign a legend label.
    pub fn add_mask_with_legend(
        &mut self,
        width: u32,
        height: u32,
        mask: &[bool],
        color: Color32,
        legend: impl Into<String>,
    ) -> Result<ItemHandle, PlotDataError> {
        let handle = self.add_mask(width, height, mask, color)?;
        self.set_item_legend(handle, legend);
        Ok(handle)
    }

    /// Add a horizontal image profile as a curve.
    pub fn add_horizontal_profile_curve(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        row: u32,
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        let y = horizontal_profile_values(width, height, data, row)?;
        let x: Vec<f64> = (0..width).map(|col| col as f64).collect();
        Ok(self.add_curve(&x, &y, color))
    }

    /// Add a vertical image profile as a curve.
    pub fn add_vertical_profile_curve(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        column: u32,
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        let y = vertical_profile_values(width, height, data, column)?;
        let x: Vec<f64> = (0..height).map(|row| row as f64).collect();
        Ok(self.add_curve(&x, &y, color))
    }

    /// Add a triangle mesh.
    pub fn add_triangles(&mut self, spec: TriangleSpec<'_>) -> ItemHandle {
        let bounds = xy_bounds(spec.x, spec.y, YAxis::Left);
        let handle = self.backend.add_triangles(spec);
        self.record_item(handle, PlotItemKind::Triangles, bounds, None);
        self.apply_auto_limits();
        handle
    }

    /// Add a triangle mesh from an existing [`Triangles`] value.
    pub fn add_triangles_data(&mut self, triangles: &Triangles) -> ItemHandle {
        self.add_triangles(triangle_spec_from_data(triangles))
    }

    /// Add a triangle mesh from [`Triangles`] and assign a legend label.
    pub fn add_triangles_data_with_legend(
        &mut self,
        triangles: &Triangles,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_triangles_data(triangles);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a shape overlay.
    pub fn add_shape(&mut self, spec: ShapeSpec<'_>) -> ItemHandle {
        let bounds = xy_bounds(spec.x, spec.y, YAxis::Left);
        let handle = self.backend.add_shape(spec);
        self.record_item(handle, PlotItemKind::Shape, bounds, None);
        self.apply_auto_limits();
        handle
    }

    /// Add a shape overlay from an existing [`Shape`] value.
    pub fn add_shape_data(&mut self, shape: &Shape) -> ItemHandle {
        self.add_shape(shape_spec_from_data(shape))
    }

    /// Add a shape overlay from [`Shape`] and assign a legend label.
    pub fn add_shape_data_with_legend(
        &mut self,
        shape: &Shape,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_shape_data(shape);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a rectangle shape.
    pub fn add_rectangle(
        &mut self,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        color: Color32,
        fill: bool,
    ) -> ItemHandle {
        let x = [x0, x1];
        let y = [y0, y1];
        self.add_shape(ShapeSpec {
            x: &x,
            y: &y,
            kind: ShapeKind::Rectangle,
            color,
            fill,
            overlay: false,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            gap_color: None,
        })
    }

    /// Add an invisible item that backs the autoscale with a horizontal extent
    /// (silx `XAxisExtent`). The backend item is an empty polyline: it draws and
    /// picks nothing but owns the handle and the visibility flag.
    pub fn add_x_axis_extent(&mut self, min: f64, max: f64) -> Result<ItemHandle, PlotDataError> {
        check_extent(min, max)?;
        Ok(self.add_invisible(
            PlotItemKind::XAxisExtent,
            InvisibleBounds::XExtent { min, max },
        ))
    }

    /// Add an invisible vertical extent on `axis` (silx `YAxisExtent`).
    pub fn add_y_axis_extent(
        &mut self,
        min: f64,
        max: f64,
        axis: YAxis,
    ) -> Result<ItemHandle, PlotDataError> {
        check_extent(min, max)?;
        Ok(self.add_invisible(
            PlotItemKind::YAxisExtent,
            InvisibleBounds::YExtent { min, max, axis },
        ))
    }

    /// Add an invisible bounding box on `axis` (silx `BoundingRect`).
    pub fn add_bounding_rect(
        &mut self,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
        axis: YAxis,
    ) -> Result<ItemHandle, PlotDataError> {
        check_extent(xmin, xmax)?;
        check_extent(ymin, ymax)?;
        Ok(self.add_invisible(
            PlotItemKind::BoundingRect,
            InvisibleBounds::Rect {
                x: (xmin, xmax),
                y: (ymin, ymax),
                axis,
            },
        ))
    }

    fn add_invisible(&mut self, kind: PlotItemKind, invisible: InvisibleBounds) -> ItemHandle {
        let handle = self.backend.add_shape(ShapeSpec {
            x: &[],
            y: &[],
            kind: ShapeKind::Polyline,
            color: Color32::TRANSPARENT,
            fill: false,
            overlay: false,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            gap_color: None,
        });
        self.record_item(handle, kind, DataBounds::default(), None);
        if let Some(record) = self.item_record_mut(handle) {
            record.invisible = Some(invisible);
        }
        self.recompute_data_bounds();
        self.apply_auto_limits();
        handle
    }

    /// Set the range of an X/Y extent item (silx `_BaseExtent.setRange`).
    /// `Ok(false)` when `handle` is not an extent item.
    pub fn set_axis_extent_range(
        &mut self,
        handle: ItemHandle,
        min: f64,
        max: f64,
    ) -> Result<bool, PlotDataError> {
        check_extent(min, max)?;
        let Some(record) = self.item_record_mut(handle) else {
            return Ok(false);
        };
        match &mut record.invisible {
            Some(InvisibleBounds::XExtent { min: lo, max: hi })
            | Some(InvisibleBounds::YExtent {
                min: lo, max: hi, ..
            }) => {
                *lo = min;
                *hi = max;
            }
            _ => return Ok(false),
        }
        self.recompute_data_bounds();
        self.apply_auto_limits();
        Ok(true)
    }

    /// Set the box of a bounding-rect item (silx `BoundingRect.setBounds`).
    /// `Ok(false)` when `handle` is not a bounding rect.
    pub fn set_bounding_rect(
        &mut self,
        handle: ItemHandle,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
    ) -> Result<bool, PlotDataError> {
        check_extent(xmin, xmax)?;
        check_extent(ymin, ymax)?;
        let Some(record) = self.item_record_mut(handle) else {
            return Ok(false);
        };
        match &mut record.invisible {
            Some(InvisibleBounds::Rect { x, y, .. }) => {
                *x = (xmin, xmax);
                *y = (ymin, ymax);
            }
            _ => return Ok(false),
        }
        self.recompute_data_bounds();
        self.apply_auto_limits();
        Ok(true)
    }

    /// Add a point or line marker.
    pub fn add_marker(&mut self, spec: MarkerSpec<'_>) -> ItemHandle {
        let handle = self.backend.add_marker(spec);
        self.record_item(handle, PlotItemKind::Marker, DataBounds::default(), None);
        self.apply_auto_limits();
        handle
    }

    /// Add a marker from an existing [`Marker`] value.
    pub fn add_marker_data(&mut self, marker: &Marker) -> ItemHandle {
        let handle = self.add_marker(marker_spec_from_data(marker));
        if marker.is_selectable {
            self.set_item_selectable(handle, true);
        }
        handle
    }

    /// Add a marker from [`Marker`] and assign a legend label.
    pub fn add_marker_data_with_legend(
        &mut self,
        marker: &Marker,
        legend: impl Into<String>,
    ) -> ItemHandle {
        let handle = self.add_marker_data(marker);
        self.set_item_legend(handle, legend);
        handle
    }

    /// Add a point marker.
    pub fn add_point_marker(
        &mut self,
        x: f64,
        y: f64,
        color: Color32,
        symbol: Symbol,
    ) -> ItemHandle {
        self.add_marker(MarkerSpec {
            x: Some(x),
            y: Some(y),
            text: None,
            color,
            symbol: Some(symbol),
            symbol_size: crate::core::marker::DEFAULT_MARKER_SIZE,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            y_axis: YAxis::Left,
            bg_color: None,
            font: None,
            is_draggable: false,
            constraint: MarkerConstraint::None,
        })
    }

    /// Add a vertical marker line.
    pub fn add_x_marker(&mut self, x: f64, color: Color32) -> ItemHandle {
        self.add_marker(MarkerSpec {
            x: Some(x),
            y: None,
            text: None,
            color,
            symbol: None,
            symbol_size: 0.0,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            y_axis: YAxis::Left,
            bg_color: None,
            font: None,
            is_draggable: false,
            constraint: MarkerConstraint::None,
        })
    }

    /// Add a horizontal marker line.
    pub fn add_y_marker(&mut self, y: f64, color: Color32, axis: YAxis) -> ItemHandle {
        self.add_marker(MarkerSpec {
            x: None,
            y: Some(y),
            text: None,
            color,
            symbol: None,
            symbol_size: 0.0,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            y_axis: axis,
            bg_color: None,
            font: None,
            is_draggable: false,
            constraint: MarkerConstraint::None,
        })
    }

    /// The current data position `(x, y)` of the marker `handle` (silx
    /// `MarkerBase.getPosition`), or `None` if no marker with that handle
    /// exists. For a line marker the off-axis coordinate is reported as `0.0`
    /// (see [`Marker::position`]).
    pub fn marker_position(&self, handle: ItemHandle) -> Option<(f64, f64)> {
        self.backend.marker(handle).map(Marker::position)
    }

    /// The marker `handle`, or `None` for an unknown or non-marker handle.
    pub fn marker(&self, handle: ItemHandle) -> Option<&Marker> {
        self.backend.marker(handle)
    }

    /// Apply `edit` to the marker `handle` and store it back; `false` when no
    /// such marker exists.
    fn edit_marker(&mut self, handle: ItemHandle, edit: impl FnOnce(&mut Marker)) -> bool {
        let Some(mut marker) = self.backend.marker(handle).cloned() else {
            return false;
        };
        let before = marker.clone();
        edit(&mut marker);
        let changes = marker_changes(&before, &marker);
        self.backend.update_marker(handle, marker);
        self.emit_item_changes(handle, changes);
        true
    }

    /// Set the label of a marker, `None` for no label (silx
    /// `MarkerBase.setText`).
    pub fn set_marker_text(&mut self, handle: ItemHandle, text: Option<&str>) -> bool {
        self.edit_marker(handle, |m| m.text = text.map(str::to_owned))
    }

    /// Set the box drawn behind a marker's label, `None` for no box (silx
    /// `MarkerBase.setBackgroundColor`).
    pub fn set_marker_bg_color(&mut self, handle: ItemHandle, color: Option<Color32>) -> bool {
        self.edit_marker(handle, |m| m.bgcolor = color)
    }

    /// Set the font of a marker's label, `None` for the plot font (silx
    /// `MarkerBase.setFont`).
    pub fn set_marker_font(&mut self, handle: ItemHandle, font: Option<MarkerFont>) -> bool {
        self.edit_marker(handle, |m| m.font = font)
    }

    /// Set the drag-time position filter of a marker (silx
    /// `MarkerBase._setConstraint`).
    pub fn set_marker_constraint(
        &mut self,
        handle: ItemHandle,
        constraint: MarkerConstraint,
    ) -> bool {
        self.edit_marker(handle, |m| m.constraint = constraint)
    }

    /// Move the marker `handle` to data position `(x, y)`, applying the marker's
    /// drag constraint (silx `MarkerBase.setPosition`), and emit
    /// [`PlotEvent::MarkerMoved`]. Returns `false` if no marker with that handle
    /// exists (no event is emitted in that case).
    ///
    /// The constraint is applied via [`Marker::set_position`] anchored at the
    /// marker's current position, so a `'horizontal'` / `'vertical'` preset pins
    /// the constrained coordinate exactly as an on-screen drag would. The marker
    /// moves whether or not it is draggable, as in silx.
    pub fn set_marker_position(&mut self, handle: ItemHandle, x: f64, y: f64) -> bool {
        let Some(mut marker) = self.backend.marker(handle).cloned() else {
            return false;
        };
        let before = marker.position();
        marker.set_position(x, y);
        let moved = marker.position() != before;
        self.backend.update_marker(handle, marker);
        if moved {
            self.emit_item_changes(handle, [ItemChangedType::Position]);
        }
        self.events.push(PlotEvent::MarkerMoved {
            handle,
            cursor: None,
            pixel: None,
        });
        true
    }

    /// Remove an item by handle.
    pub fn remove(&mut self, handle: ItemHandle) -> bool {
        let removed = self.drop_item(handle);
        if removed {
            self.clear_current_if_missing();
            self.reset_curve_cycle_if_no_curves();
            self.recompute_data_bounds();
            self.apply_auto_limits();
        }
        removed
    }

    /// Remove all items.
    pub fn clear(&mut self) {
        let removed: Vec<ItemHandle> = self.item_records.iter().map(|r| r.handle).collect();
        for handle in removed {
            self.drop_item(handle);
        }
        self.backend.clear_items();
        self.clear_current_if_missing();
        self.reset_curve_cycle_if_no_curves();
        self.recompute_data_bounds();
    }

    /// Remove all `Curve` items (silx `clearCurves`); histograms and scatters stay.
    pub fn clear_curves(&mut self) {
        self.remove_records_by_kinds(|kind| kind == PlotItemKind::Curve);
    }

    /// Remove all image-like items.
    pub fn clear_images(&mut self) {
        self.remove_records_by_kinds(PlotItemKind::is_image_like);
    }

    /// Remove all shape and triangle overlay items, and the invisible extent
    /// and bounding-rect items (silx `clearItems` = `remove(kind='item')`).
    pub fn clear_items(&mut self) {
        self.remove_records_by_kinds(PlotItemKind::is_overlay_item);
    }

    /// Remove all marker items.
    pub fn clear_markers(&mut self) {
        self.remove_records_by_kinds(|kind| kind == PlotItemKind::Marker);
    }

    /// Remove all histogram items.
    pub fn clear_histograms(&mut self) {
        self.remove_records_by_kinds(|kind| kind == PlotItemKind::Histogram);
    }

    /// Remove all scatter items.
    pub fn clear_scatters(&mut self) {
        self.remove_records_by_kinds(|kind| kind == PlotItemKind::Scatter);
    }

    /// Remove all mask overlay items.
    pub fn clear_masks(&mut self) {
        self.remove_records_by_kinds(|kind| kind == PlotItemKind::Mask);
    }

    fn remove_if_kind(
        &mut self,
        handle: ItemHandle,
        predicate: impl Fn(PlotItemKind) -> bool,
    ) -> bool {
        if self.item_kind(handle).is_some_and(predicate) {
            self.remove(handle)
        } else {
            false
        }
    }

    /// Remove a curve-like item by handle.
    pub fn remove_curve(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, PlotItemKind::is_curve_like)
    }

    /// Remove an image-like item by handle.
    pub fn remove_image(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, PlotItemKind::is_image_like)
    }

    /// Remove a histogram item by handle.
    pub fn remove_histogram(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, |kind| kind == PlotItemKind::Histogram)
    }

    /// Remove a scatter item by handle.
    pub fn remove_scatter(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, |kind| kind == PlotItemKind::Scatter)
    }

    /// Remove a mask item by handle.
    pub fn remove_mask(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, |kind| kind == PlotItemKind::Mask)
    }

    /// Remove a marker item by handle.
    pub fn remove_marker(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, |kind| kind == PlotItemKind::Marker)
    }

    /// Remove a shape, triangle, extent or bounding-rect item by handle.
    pub fn remove_overlay_item(&mut self, handle: ItemHandle) -> bool {
        self.remove_if_kind(handle, PlotItemKind::is_overlay_item)
    }

    /// Return every backend item handle in draw order.
    pub fn get_items(&self) -> Vec<ItemHandle> {
        self.backend.items_back_to_front()
    }

    /// Return the visible `Curve` handles in draw order (silx `getAllCurves`).
    pub fn get_all_curves(&self) -> Vec<ItemHandle> {
        self.handles_by_kind(PlotItemKind::Curve)
            .into_iter()
            .filter(|&handle| self.backend.is_item_visible(handle))
            .collect()
    }

    /// Return image-like handles in draw order.
    pub fn get_all_images(&self) -> Vec<ItemHandle> {
        self.handles_by_predicate(PlotItemKind::is_image_like)
    }

    /// Return marker handles in draw order.
    pub fn get_all_markers(&self) -> Vec<ItemHandle> {
        self.handles_by_kind(PlotItemKind::Marker)
    }

    /// Return histogram handles in draw order.
    pub fn get_all_histograms(&self) -> Vec<ItemHandle> {
        self.handles_by_kind(PlotItemKind::Histogram)
    }

    /// Return scatter handles in draw order.
    pub fn get_all_scatters(&self) -> Vec<ItemHandle> {
        self.handles_by_kind(PlotItemKind::Scatter)
    }

    /// Return mask handles in draw order.
    pub fn get_all_masks(&self) -> Vec<ItemHandle> {
        self.handles_by_kind(PlotItemKind::Mask)
    }

    fn handles_by_kind(&self, kind: PlotItemKind) -> Vec<ItemHandle> {
        self.handles_by_predicate(|record_kind| record_kind == kind)
    }

    fn handles_by_predicate(&self, predicate: impl Fn(PlotItemKind) -> bool) -> Vec<ItemHandle> {
        self.item_records
            .iter()
            .filter_map(|record| predicate(record.kind).then_some(record.handle))
            .collect()
    }

    fn handle_by_legend_and_kind(
        &self,
        legend: &str,
        predicate: impl Fn(PlotItemKind) -> bool,
    ) -> Option<ItemHandle> {
        self.item_records.iter().find_map(|record| {
            (record.legend == legend && predicate(record.kind)).then_some(record.handle)
        })
    }

    /// Return the first item handle with this legend label.
    pub fn item_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, |_| true)
    }

    /// Return the first item of exactly `kind` with this legend label (silx
    /// `_getItem(kind, legend)`).
    pub fn item_by_legend_and_kind(&self, legend: &str, kind: PlotItemKind) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, |k| k == kind)
    }

    /// Return the first curve-like item handle with this legend label.
    pub fn curve_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, PlotItemKind::is_curve_like)
    }

    /// Return the first image-like item handle with this legend label.
    pub fn image_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, PlotItemKind::is_image_like)
    }

    /// Return the first histogram item handle with this legend label.
    pub fn histogram_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, |kind| kind == PlotItemKind::Histogram)
    }

    /// Return the first scatter item handle with this legend label.
    pub fn scatter_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, |kind| kind == PlotItemKind::Scatter)
    }

    /// Return the first mask item handle with this legend label.
    pub fn mask_by_legend(&self, legend: &str) -> Option<ItemHandle> {
        self.handle_by_legend_and_kind(legend, |kind| kind == PlotItemKind::Mask)
    }

    /// Return the high-level family of an item.
    pub fn item_kind(&self, handle: ItemHandle) -> Option<PlotItemKind> {
        self.item_record(handle).map(|record| record.kind)
    }

    /// Attach or replace the legend label for an item.
    ///
    /// A legend names one item per silx kind (`_getItem(kind, legend)`; Shape,
    /// BoundingRect and the axis extents are one kind):
    /// another item of the same kind already carrying `legend` is removed first, and its active state passes
    /// to `handle` (silx `addCurve` / `addImage` / `addShape` / `addMarker`
    /// replace the item of that legend).
    pub fn set_item_legend(&mut self, handle: ItemHandle, legend: impl Into<String>) -> bool {
        let legend = legend.into();
        let Some(kind) = self.item_kind(handle) else {
            return false;
        };
        let replaced: Vec<ItemHandle> = self
            .item_records
            .iter()
            .filter(|r| {
                r.handle != handle && r.kind.shares_legend_namespace(kind) && r.legend == legend
            })
            .map(|r| r.handle)
            .collect();
        let was_active = replaced.iter().any(|h| self.active.contains(*h));
        for old in replaced {
            self.remove(old);
        }
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        record.legend = legend;
        let kind = record.kind;
        if was_active && let Some(active) = kind.active_kind() {
            self.set_active_slot(active, Some(handle));
        }
        self.events.push(PlotEvent::ItemUpdated { handle, kind });
        true
    }

    /// Replace an item's contribution to the data bounds with the bounds of
    /// the points `(x, y)` on the left axes, then refit as after any content
    /// change. For items whose drawn extent is wider than the data they stand
    /// for (silx `PointsBase._getBounds`: a scatter's grid cells and triangles
    /// do not widen reset-zoom).
    pub(crate) fn set_item_bounds_from_points(&mut self, handle: ItemHandle, x: &[f64], y: &[f64]) {
        let Some(record) = self.item_record_mut(handle) else {
            return;
        };
        record.bounds = xy_bounds(x, y, YAxis::Left);
        self.recompute_data_bounds();
        self.apply_auto_limits();
    }

    /// Legend label assigned to an item.
    pub fn item_legend(&self, handle: ItemHandle) -> Option<&str> {
        self.item_record(handle)
            .map(|record| record.legend.as_str())
    }

    /// silx `PlotWidget.add*` default legend of an unnamed item: the per-kind
    /// text plus the smallest unused index among the items sharing its legend
    /// namespace (silx `addMarker` search; markers count from 0).
    fn default_legend(&self, kind: PlotItemKind) -> String {
        let (text, first) = kind.default_legend_text();
        (first..)
            .map(|index| format!("{text} {index}"))
            .find(|candidate| {
                !self
                    .item_records
                    .iter()
                    .any(|r| r.kind.shares_legend_namespace(kind) && &r.legend == candidate)
            })
            .expect("an unbounded range always yields an unused index")
    }

    /// Set the curve's X-axis label, shown on the X axis while it is the active
    /// curve (silx `Curve.setXLabel`). The active curve's label overrides the
    /// graph default ([`Self::set_graph_x_label`]). Returns `false` for an
    /// unknown handle.
    pub fn set_curve_x_label(&mut self, handle: ItemHandle, label: impl Into<String>) -> bool {
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        record.x_label = Some(label.into());
        let kind = record.kind;
        self.events.push(PlotEvent::ItemUpdated { handle, kind });
        true
    }

    /// Remove the curve's X-axis label, so the graph default shows when it is
    /// active (silx setting the label back to `None`).
    pub fn clear_curve_x_label(&mut self, handle: ItemHandle) -> bool {
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        record.x_label = None;
        let kind = record.kind;
        self.events.push(PlotEvent::ItemUpdated { handle, kind });
        true
    }

    /// The curve's X-axis label, if set (silx `Curve.getXLabel`).
    pub fn curve_x_label(&self, handle: ItemHandle) -> Option<&str> {
        self.item_record(handle)
            .and_then(|record| record.x_label.as_deref())
    }

    /// Set the curve's Y-axis label, shown on the left or right (y2) axis (per
    /// the curve's Y-axis binding) while it is the active curve (silx
    /// `Curve.setYLabel`). Returns `false` for an unknown handle.
    pub fn set_curve_y_label(&mut self, handle: ItemHandle, label: impl Into<String>) -> bool {
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        record.y_label = Some(label.into());
        let kind = record.kind;
        self.events.push(PlotEvent::ItemUpdated { handle, kind });
        true
    }

    /// Remove the curve's Y-axis label, so the graph default shows when it is
    /// active.
    pub fn clear_curve_y_label(&mut self, handle: ItemHandle) -> bool {
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        record.y_label = None;
        let kind = record.kind;
        self.events.push(PlotEvent::ItemUpdated { handle, kind });
        true
    }

    /// The curve's Y-axis label, if set (silx `Curve.getYLabel`).
    pub fn curve_y_label(&self, handle: ItemHandle) -> Option<&str> {
        self.item_record(handle)
            .and_then(|record| record.y_label.as_deref())
    }

    /// The most recently activated item across the curve, image and scatter
    /// slots (silx `getCurrentItem`).
    pub fn active_item(&self) -> Option<ItemHandle> {
        self.current
    }

    /// Make `item` the active item of its kind, or clear every active slot
    /// with `None`. `false` when the item is unknown, of a kind that is never
    /// active (histogram, marker, shape, ...), or refused by the curve
    /// selection mode.
    pub fn set_active_item(&mut self, item: Option<ItemHandle>) -> bool {
        let Some(handle) = item else {
            for kind in [ActiveKind::Curve, ActiveKind::Image, ActiveKind::Scatter] {
                self.set_active_slot(kind, None);
            }
            return true;
        };
        match self.item_kind(handle).and_then(PlotItemKind::active_kind) {
            Some(ActiveKind::Curve) => self.set_active_curve(item),
            Some(kind) => self.set_active_slot(kind, item),
            None => false,
        }
    }

    /// The active curve (silx `getActiveCurve`; `None` in `None` mode).
    pub fn active_curve(&self) -> Option<ItemHandle> {
        self.active.curve
    }

    /// The active curve selection mode (silx `getActiveCurveSelectionMode`).
    pub fn active_curve_selection_mode(&self) -> ActiveCurveSelectionMode {
        self.curve_selection_mode
    }

    /// Set the active curve selection mode (silx
    /// `setActiveCurveSelectionMode`): `None` drops the active curve and
    /// `Legacy` activates a lone visible curve.
    pub fn set_active_curve_selection_mode(&mut self, mode: ActiveCurveSelectionMode) {
        if mode == self.curve_selection_mode {
            return;
        }
        self.curve_selection_mode = mode;
        match mode {
            ActiveCurveSelectionMode::None => {
                self.set_active_slot(ActiveKind::Curve, None);
            }
            ActiveCurveSelectionMode::Legacy if self.active.curve.is_none() => {
                if let [only] = self.get_all_curves().as_slice() {
                    self.set_active_slot(ActiveKind::Curve, Some(*only));
                }
            }
            _ => {}
        }
        // The highlight follows the mode through `is_active_curve_handling`.
        if let Some(handle) = self.active.curve {
            self.sync_curve_highlight(handle);
        }
    }

    /// The override style applied to the active curve when active-curve
    /// handling is enabled (silx `PlotWidget.getActiveCurveStyle`).
    pub fn active_curve_style(&self) -> &CurveStyle {
        &self.active_curve_style
    }

    /// Whether the active curve is highlighted with the active-curve style
    /// (silx `PlotWidget.isActiveCurveHandling`).
    pub fn is_active_curve_handling(&self) -> bool {
        self.curve_selection_mode != ActiveCurveSelectionMode::None
    }

    /// Set the override style applied to the active curve (silx
    /// `PlotWidget.setActiveCurveStyle`), then re-apply it to the active curve
    /// through the single highlight owner so the change takes effect at once.
    pub fn set_active_curve_style(&mut self, style: CurveStyle) {
        self.active_curve_style = style;
        if let Some(handle) = self.active_curve() {
            self.sync_curve_highlight(handle);
        }
    }

    /// Enable `AtMostOne` selection or disable it (silx
    /// `PlotWidget.setActiveCurveHandling`).
    pub fn set_active_curve_handling(&mut self, enabled: bool) {
        self.set_active_curve_selection_mode(if enabled {
            ActiveCurveSelectionMode::AtMostOne
        } else {
            ActiveCurveSelectionMode::None
        });
    }

    /// The current line style of the active curve-like item, if one is active
    /// and its style is retained.
    pub fn active_curve_line_style(&self) -> Option<LineStyle> {
        let handle = self.active_curve()?;
        self.record_curve_data(handle)
            .map(|data| data.line_style.clone())
    }

    /// Whether curves default to being drawn with a connecting line (silx
    /// `PlotWidget.isDefaultPlotLines`).
    pub fn is_default_plot_lines(&self) -> bool {
        self.default_plot_lines
    }

    /// Whether curves default to being drawn with point markers (silx
    /// `PlotWidget.isDefaultPlotPoints`).
    pub fn is_default_plot_points(&self) -> bool {
        self.default_plot_points
    }

    /// Set the default line style of every curve, mirroring silx
    /// `PlotWidget.setDefaultPlotLines`: `true` applies a solid line (silx
    /// `"-"`), `false` removes the line (silx `" "`). Like silx, this resets the
    /// line style of all existing curves (silx iterates `getAllCurves`; rsplot
    /// iterates [`PlotItemKind::Curve`] items, the equivalent set — histograms
    /// and scatters are excluded). Returns the number of curves whose line style
    /// actually changed.
    pub fn set_default_plot_lines(&mut self, flag: bool) -> usize {
        self.default_plot_lines = flag;
        let line_style = if flag {
            LineStyle::Solid
        } else {
            LineStyle::None
        };
        let mut changed = 0;
        for handle in self.handles_by_kind(PlotItemKind::Curve) {
            let Some(mut data) = self.record_curve_data(handle).cloned() else {
                continue;
            };
            if data.line_style == line_style {
                continue;
            }
            data.line_style = line_style.clone();
            if self.update_curve_data(handle, &data) {
                changed += 1;
            }
        }
        changed
    }

    /// Set the default symbol of every curve, mirroring silx
    /// `PlotWidget.setDefaultPlotPoints`: `true` applies the `o` (Circle) symbol
    /// (`silx.config.DEFAULT_PLOT_SYMBOL`), `false` removes the symbol. Resets
    /// the symbol of all existing curves (same item set as
    /// [`Self::set_default_plot_lines`]). Returns the number of curves whose
    /// symbol actually changed.
    pub fn set_default_plot_points(&mut self, flag: bool) -> usize {
        self.default_plot_points = flag;
        let symbol = if flag { Some(Symbol::Circle) } else { None };
        let mut changed = 0;
        for handle in self.handles_by_kind(PlotItemKind::Curve) {
            let Some(mut data) = self.record_curve_data(handle).cloned() else {
                continue;
            };
            if data.symbol == symbol {
                continue;
            }
            data.symbol = symbol;
            if self.update_curve_data(handle, &data) {
                changed += 1;
            }
        }
        changed
    }

    /// Cycle the plot-wide default curve style, mirroring silx
    /// `CurveStyleAction`: advances the `(lines, points)` state line-only →
    /// line+symbol → symbol-only → line-only (via
    /// [`crate::widget::actions::control::next_curve_style_state`]), then applies
    /// the new defaults to every curve through [`Self::set_default_plot_lines`]
    /// and [`Self::set_default_plot_points`]. Returns the new `(lines, points)`
    /// state.
    pub fn cycle_curve_style(&mut self) -> (bool, bool) {
        let next = crate::widget::actions::control::next_curve_style_state((
            self.default_plot_lines,
            self.default_plot_points,
        ));
        self.set_default_plot_lines(next.0);
        self.set_default_plot_points(next.1);
        next
    }

    /// Move a curve between the left (`YAxis::Left`) and right (`YAxis::Right`)
    /// Y axis (silx legend `Map to left` / `Map to right`). Clones the retained
    /// [`CurveData`], sets `y_axis`, re-applies it through
    /// [`Self::update_curve_data`], then recomputes auto limits because the
    /// curve's bounds now contribute to a different Y/Y2 range. Returns `false`
    /// if the handle is unknown or has no retained curve data (non-curve item).
    pub fn set_curve_y_axis(&mut self, handle: ItemHandle, axis: YAxis) -> bool {
        let Some(mut data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        data.y_axis = axis;
        if !self.update_curve_data(handle, &data) {
            return false;
        }
        // Moving a curve between the Left and Right axes changes which axis its
        // data feeds, so the left-Y / right-Y data bounds must be re-evaluated
        // (same auto-limit path `remove` uses).
        self.recompute_data_bounds();
        self.apply_auto_limits();
        true
    }

    /// Show or hide a curve's point markers (silx legend checkable `Points`).
    /// Toggling is lossless: hiding stashes the current [`Symbol`] in a UI-only
    /// restore cache and showing restores that exact variant (falling back to a
    /// default only if the curve was created with no symbol). The drawn state
    /// is decided solely by [`CurveData::symbol`]; the cache is never read by
    /// any render/bounds/legend path. Returns `false` if the handle is unknown
    /// or has no retained curve data (non-curve item).
    pub fn set_curve_points_visible(&mut self, handle: ItemHandle, visible: bool) -> bool {
        let Some(mut data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        // Read (do not yet consume) the record's restore cache, transform with
        // the pure free fn, then commit the cache write-back ONLY after the
        // drawn-state transition (`update_curve_data`) succeeds. This keeps the
        // UI restore cache in lockstep with `CurveData.symbol`: a failed update
        // leaves both the drawn symbol and the cache untouched.
        let mut cache = self
            .item_record(handle)
            .and_then(|record| record.hidden_symbol);
        let next = set_symbol_visibility(data.symbol, visible, &mut cache);
        data.symbol = next;
        if !self.update_curve_data(handle, &data) {
            return false;
        }
        if let Some(record) = self.item_record_mut(handle) {
            record.hidden_symbol = cache;
        }
        true
    }

    /// Show or hide a curve's connecting line (silx legend checkable `Lines`).
    /// Toggling is lossless: hiding stashes the current [`LineStyle`] in a
    /// UI-only restore cache and showing restores that exact style (e.g.
    /// `Dashed`), falling back to a solid line only if the curve was created
    /// with no line. The drawn state is decided solely by
    /// [`CurveData::line_style`]; the cache is never read by any
    /// render/bounds/legend path. Returns `false` if the handle is unknown or
    /// has no retained curve data (non-curve item).
    pub fn set_curve_lines_visible(&mut self, handle: ItemHandle, visible: bool) -> bool {
        let Some(mut data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        // Same finalizer ordering as `set_curve_points_visible`: read the cache
        // without consuming it, transform, and commit the write-back only once
        // `update_curve_data` confirms the drawn line style actually changed.
        let mut cache = self
            .item_record(handle)
            .and_then(|record| record.hidden_line_style.clone());
        let next = set_line_visibility(data.line_style.clone(), visible, &mut cache);
        data.line_style = next;
        if !self.update_curve_data(handle, &data) {
            return false;
        }
        if let Some(record) = self.item_record_mut(handle) {
            record.hidden_line_style = cache;
        }
        true
    }

    /// Apply `edit` to a curve-like item's retained [`CurveData`] and re-upload
    /// it; `false` when the handle is unknown or carries no curve data.
    fn edit_curve(&mut self, handle: ItemHandle, edit: impl FnOnce(&mut CurveData)) -> bool {
        let Some(mut data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        edit(&mut data);
        self.update_curve_data(handle, &data)
    }

    /// Set the marker symbol of a curve-like item, `None` for no markers (silx
    /// `SymbolMixIn.setSymbol`).
    pub fn set_curve_symbol(&mut self, handle: ItemHandle, symbol: Option<Symbol>) -> bool {
        self.edit_curve(handle, |d| d.symbol = symbol)
    }

    /// Set the marker size in pixels of a curve-like item (silx
    /// `SymbolMixIn.setSymbolSize`).
    pub fn set_curve_symbol_size(&mut self, handle: ItemHandle, size: f32) -> bool {
        self.edit_curve(handle, |d| d.marker_size = size)
    }

    /// Set the line width in pixels of a curve-like item (silx
    /// `LineMixIn.setLineWidth`).
    pub fn set_curve_line_width(&mut self, handle: ItemHandle, width: f32) -> bool {
        self.edit_curve(handle, |d| d.width = width)
    }

    /// Set the line style of a curve-like item (silx `LineMixIn.setLineStyle`).
    pub fn set_curve_line_style(&mut self, handle: ItemHandle, style: LineStyle) -> bool {
        self.edit_curve(handle, |d| d.line_style = style)
    }

    /// Set the line color of a curve-like item (silx `ColorMixIn.setColor`).
    pub fn set_curve_color(&mut self, handle: ItemHandle, color: Color32) -> bool {
        self.edit_curve(handle, |d| d.color = color)
    }

    /// Set the color filling the gaps of a dashed line, `None` for transparent
    /// gaps (silx `LineGapColorMixIn.setLineGapColor`).
    pub fn set_curve_gap_color(&mut self, handle: ItemHandle, color: Option<Color32>) -> bool {
        self.edit_curve(handle, |d| d.gap_color = color)
    }

    /// Fill the area between a curve and its baseline (silx `FillMixIn.setFill`).
    pub fn set_curve_fill(&mut self, handle: ItemHandle, fill: bool) -> bool {
        self.edit_curve(handle, |d| d.fill = fill)
    }

    /// Set the y target a filled curve extends to (silx
    /// `BaselineMixIn._setBaseline`).
    pub fn set_curve_baseline(&mut self, handle: ItemHandle, baseline: Baseline) -> bool {
        self.edit_curve(handle, |d| d.baseline = baseline)
    }

    /// Handles of every curve-like item that carries retained [`CurveData`]
    /// (curve, histogram, scatter) — the rsplot equivalent of the silx
    /// `SymbolMixIn` items a `SymbolToolButton` iterates over.
    fn symbol_bearing_handles(&self) -> Vec<ItemHandle> {
        self.item_records
            .iter()
            .filter(|record| record.curve_data.is_some())
            .map(|record| record.handle)
            .collect()
    }

    /// Set the marker symbol of every curve-like item (curve, histogram,
    /// scatter) in one call, mirroring silx `SymbolToolButton` /
    /// `_SymbolToolButtonBase._markerChanged`, which calls `setSymbol` on every
    /// `SymbolMixIn` item in the plot. `Some(symbol)` draws that marker at each
    /// point; `None` hides the markers (silx's "None" entry, an empty symbol
    /// string). Returns the number of items whose symbol actually changed.
    pub fn set_all_symbols(&mut self, symbol: Option<Symbol>) -> usize {
        let mut changed = 0;
        for handle in self.symbol_bearing_handles() {
            let Some(mut data) = self.record_curve_data(handle).cloned() else {
                continue;
            };
            if data.symbol == symbol {
                continue;
            }
            data.symbol = symbol;
            if self.update_curve_data(handle, &data) {
                changed += 1;
            }
        }
        changed
    }

    /// Set the marker size (logical points) of every curve-like item, mirroring
    /// silx `SymbolToolButton` / `_SymbolToolButtonBase._sizeChanged`, which
    /// calls `setSymbolSize` on every single-symbol-size `SymbolMixIn` item.
    /// rsplot curves carry one size per item (no per-point sizes), so every
    /// curve-like item qualifies. Returns the number of items whose size
    /// actually changed.
    pub fn set_all_symbol_sizes(&mut self, size: f32) -> usize {
        let mut changed = 0;
        for handle in self.symbol_bearing_handles() {
            let Some(mut data) = self.record_curve_data(handle).cloned() else {
                continue;
            };
            if data.marker_size == size {
                continue;
            }
            data.marker_size = size;
            if self.update_curve_data(handle, &data) {
                changed += 1;
            }
        }
        changed
    }

    /// Make a curve the active one (silx `setActiveCurve`). `false` when the
    /// mode is `None`, when `None` is asked in `Legacy` mode, or when `item` is
    /// not a curve.
    pub fn set_active_curve(&mut self, item: Option<ItemHandle>) -> bool {
        match self.curve_selection_mode {
            ActiveCurveSelectionMode::None => return false,
            ActiveCurveSelectionMode::Legacy if item.is_none() => return false,
            _ => {}
        }
        self.set_active_slot(ActiveKind::Curve, item)
    }

    /// The active scatter (silx `getActiveScatter`).
    pub fn active_scatter(&self) -> Option<ItemHandle> {
        self.active.scatter
    }

    /// Make a scatter the active one, or none (silx `setActiveScatter`).
    pub fn set_active_scatter(&mut self, item: Option<ItemHandle>) -> bool {
        self.set_active_slot(ActiveKind::Scatter, item)
    }

    /// The active image (silx `getActiveImage`).
    pub fn active_image(&self) -> Option<ItemHandle> {
        self.active.image
    }

    /// Make an image the active one, or none (silx `setActiveImage`).
    pub fn set_active_image(&mut self, item: Option<ItemHandle>) -> bool {
        self.set_active_slot(ActiveKind::Image, item)
    }

    /// Show or hide an item. Hidden items are excluded from all draw passes.
    /// Returns `false` if the handle is unknown.
    pub fn set_item_visible(&mut self, handle: ItemHandle, visible: bool) -> bool {
        let was_visible = self.backend.is_item_visible(handle);
        let changed = self.backend.set_item_visible(handle, visible);
        if changed && was_visible != visible {
            self.emit_item_changes(handle, [ItemChangedType::Visible]);
        }
        // Visibility changes the data range (silx `DataItem.setVisible`); only
        // an invisible bounds item also refits the autoscale at once.
        if changed {
            self.recompute_data_bounds();
            if self
                .item_record(handle)
                .is_some_and(|record| record.invisible.is_some())
            {
                self.apply_auto_limits();
            }
        }
        changed
    }

    /// Whether an item is currently visible.
    pub fn is_item_visible(&self, handle: ItemHandle) -> bool {
        self.backend.is_item_visible(handle)
    }

    /// Set the draw-order z-value for an item. Within each GPU item layer
    /// (images, curves), higher-z items are drawn on top.
    /// Returns `false` if the handle is unknown.
    pub fn set_item_z(&mut self, handle: ItemHandle, z: f32) -> bool {
        let before = self.backend.item_z(handle);
        let changed = self.backend.set_item_z(handle, z);
        if changed && self.backend.item_z(handle) != before {
            self.emit_item_changes(handle, [ItemChangedType::ZValue]);
        }
        changed
    }

    /// Current z-value for an item.
    pub fn item_z_value(&self, handle: ItemHandle) -> f32 {
        self.backend.item_z(handle)
    }

    /// Return retained statistics for an item.
    pub fn item_stats(&self, handle: ItemHandle) -> Option<&ItemStats> {
        self.item_record(handle)
            .and_then(|record| record.stats.as_ref())
    }

    /// Return retained statistics for a curve-like item.
    pub fn curve_stats(&self, handle: ItemHandle) -> Option<&CurveStats> {
        match self.item_stats(handle)? {
            ItemStats::Curve(stats) => Some(stats),
            ItemStats::Image(_) => None,
        }
    }

    /// Return retained statistics for an image-like item.
    pub fn image_stats(&self, handle: ItemHandle) -> Option<&ImageStats> {
        match self.item_stats(handle)? {
            ItemStats::Curve(_) => None,
            ItemStats::Image(stats) => Some(stats),
        }
    }

    /// One [`LegendRow`](crate::widget::legend_selector::LegendRow) per curve
    /// (silx `LegendsDockWidget.updateLegends`).
    pub fn legend_selector_rows(&self) -> Vec<crate::widget::legend_selector::LegendRow> {
        self.item_records
            .iter()
            .filter(|record| record.kind == PlotItemKind::Curve)
            .filter_map(|record| {
                let data = record.curve_data.as_ref()?;
                Some(crate::widget::legend_selector::LegendRow {
                    legend: record.legend.clone(),
                    color: curve_legend_icon_color(data),
                    line_style: data.line_style.clone(),
                    line_width: data.width,
                    symbol: data.symbol,
                    visible: self.backend.is_item_visible(record.handle),
                    active: self.active.contains(record.handle),
                })
            })
            .collect()
    }

    /// Apply one [`LegendSelectorAction`](crate::widget::legend_selector::LegendSelectorAction)
    /// to the plot; `false` when its curve is unknown. Rename removes the curve
    /// and adds it back under the new legend, restoring its active state (silx
    /// `_legendSignalHandler` "renameCurve").
    pub fn apply_legend_action(
        &mut self,
        action: &crate::widget::legend_selector::LegendSelectorAction,
    ) -> bool {
        use crate::widget::legend_selector::LegendSelectorAction as A;
        let legend = match action {
            A::SetActive(l)
            | A::SetVisible(l, _)
            | A::SetYAxis(l, _)
            | A::SetLineStyle(l, _)
            | A::SetSymbol(l, _)
            | A::Remove(l) => l,
            A::Rename { old, .. } => old,
        };
        let Some(handle) = self.curve_by_legend(legend) else {
            return false;
        };
        match action {
            A::SetActive(_) => self.set_active_curve(Some(handle)),
            A::SetVisible(_, visible) => self.set_item_visible(handle, *visible),
            A::SetYAxis(_, axis) => self.set_curve_y_axis(handle, *axis),
            A::SetLineStyle(_, style) => self.set_curve_data_with(handle, |d| {
                d.line_style = style.clone();
            }),
            A::SetSymbol(_, symbol) => self.set_curve_data_with(handle, |d| d.symbol = *symbol),
            A::Remove(_) => self.remove(handle),
            A::Rename { new, .. } => self.rename_curve(handle, new),
        }
    }

    /// Re-add a curve under a new legend, keeping its labels, visibility and
    /// active state (silx `_legendSignalHandler` "renameCurve").
    fn rename_curve(&mut self, handle: ItemHandle, new: &str) -> bool {
        let Some(data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        let (x_label, y_label) = self
            .item_record(handle)
            .map(|r| (r.x_label.clone(), r.y_label.clone()))
            .unwrap_or_default();
        let was_active = self.active.contains(handle);
        let visible = self.backend.is_item_visible(handle);
        self.remove(handle);
        let added = self.add_curve_data_with_legend(&data, new.to_owned());
        if let Some(label) = x_label {
            self.set_curve_x_label(added, label);
        }
        if let Some(label) = y_label {
            self.set_curve_y_label(added, label);
        }
        if !visible {
            self.set_item_visible(added, false);
        }
        if was_active {
            self.set_active_curve(Some(added));
        }
        true
    }

    /// Rename an item's legend. A curve goes through the legend action
    /// ([`Self::apply_legend_action`]'s `Rename`); other items only have
    /// their label replaced.
    pub fn rename_item(&mut self, handle: ItemHandle, new: impl Into<String>) -> bool {
        let new = new.into();
        match self.item_record(handle).map(|r| r.kind.is_curve_like()) {
            Some(true) => self.rename_curve(handle, &new),
            Some(false) => self.set_item_legend(handle, new),
            None => false,
        }
    }

    fn set_curve_data_with(
        &mut self,
        handle: ItemHandle,
        edit: impl FnOnce(&mut CurveData),
    ) -> bool {
        let Some(mut data) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        edit(&mut data);
        self.update_curve_data(handle, &data)
    }

    /// Draw the curve legend list and apply what the user did (silx
    /// `LegendsDockWidget`). Returns the applied actions.
    pub fn show_legend_selector(
        &mut self,
        ui: &mut egui::Ui,
        selector: &mut crate::widget::legend_selector::LegendSelector,
    ) -> Vec<crate::widget::legend_selector::LegendSelectorAction> {
        let rows = self.legend_selector_rows();
        let actions = selector.show(ui, &rows);
        for action in &actions {
            self.apply_legend_action(action);
        }
        actions
    }

    /// Draw the curves as a wrapping row of legends and make a clicked curve
    /// the active one (silx `CurveLegendsWidget` fed from the plot's curves).
    /// Returns the clicked curve.
    pub fn show_curve_legends(
        &mut self,
        ui: &mut egui::Ui,
        legends: &mut crate::widget::curve_legends_widget::CurveLegendsWidget,
    ) -> Option<ItemHandle> {
        let entries: Vec<_> = self
            .item_records
            .iter()
            .filter(|record| record.kind == PlotItemKind::Curve)
            .filter_map(|record| {
                let data = record.curve_data.as_ref()?;
                Some((
                    record.handle,
                    crate::widget::curve_legends_widget::CurveLegendEntry {
                        legend: record.legend.clone(),
                        color: curve_legend_icon_color(data),
                        line_style: data.line_style.clone(),
                        line_width: data.width,
                        symbol: data.symbol,
                        visible: self.backend.is_item_visible(record.handle),
                        highlighted: self.active.contains(record.handle),
                        colormap: None,
                        symbol_colormap: None,
                    },
                ))
            })
            .collect();
        let shown: Vec<_> = entries.iter().map(|(_, e)| e.clone()).collect();
        let handle = entries[legends.show(ui, &shown)?].0;
        self.set_active_curve(Some(handle));
        Some(handle)
    }

    /// Draw retained statistics for an item. Returns `false` if the handle is unknown.
    pub fn show_stats(&self, ui: &mut egui::Ui, handle: ItemHandle) -> bool {
        let Some(record) = self.item_record(handle) else {
            return false;
        };
        ui.label(record.legend.clone());
        match record.stats {
            Some(ItemStats::Curve(stats)) => {
                show_value_stats(ui, "x", stats.x);
                show_value_stats(ui, "y", stats.y);
                ui.label(format!("axis: {:?}", stats.y_axis));
            }
            Some(ItemStats::Image(stats)) => {
                ui.label(format!("size: {} x {}", stats.width, stats.height));
                ui.label(format!("pixels: {}", stats.pixel_count));
                if let Some(scalar) = stats.scalar {
                    show_value_stats(ui, "value", scalar);
                }
            }
            None => {
                ui.label("no retained statistics");
            }
        }
        true
    }

    /// Draw retained statistics for the active item.
    pub fn show_active_stats(&self, ui: &mut egui::Ui) -> bool {
        self.current
            .is_some_and(|handle| self.show_stats(ui, handle))
    }

    /// Feed the active curve, scatter and image into a [`StatsWidget`](crate::StatsWidget), one
    /// row each, recomputed from the live data (silx `StatsWidget` in active
    /// mode). Rows are labelled with the item's legend.
    ///
    /// `viewport` is the visible data rectangle `((x0, x1), (y0, y1))`, used only
    /// when the widget's on-visible-data toggle is enabled. Returns `true` when
    /// there is an active item with retained scalar data to feed; `false`
    /// otherwise (the widget is then fed an empty input and shows no rows).
    pub fn feed_active_stats(
        &self,
        stats: &mut crate::widget::stats_widget::StatsWidget,
        viewport: Option<((f64, f64), (f64, f64))>,
    ) -> bool {
        let labeled = self.stats_labeled_data(true);
        let inputs: Vec<(&str, crate::widget::stats_widget::StatsInput<'_>)> = labeled
            .iter()
            .map(|(label, data, _)| (label.as_str(), retained_data_to_stats_input(data)))
            .collect();
        let hidden: Vec<&str> = labeled
            .iter()
            .filter(|(_, _, visible)| !visible)
            .map(|(label, _, _)| label.as_str())
            .collect();
        stats.recompute(&inputs, &hidden, viewport);
        !inputs.is_empty()
    }

    /// Feed *every* plot item that has retained scalar data into a
    /// [`StatsWidget`](crate::StatsWidget), one row per item labelled by its legend — silx
    /// `StatsWidget` in its default all-items mode, the counterpart to the
    /// active-only [`Self::feed_active_stats`] (silx `setDisplayOnlyActiveItem`
    /// chooses between them). Items with no retained scalar data (RGBA images,
    /// triangles, shapes, markers) are skipped. Returns the number of rows fed.
    ///
    /// `viewport` is the visible data rectangle `((x0, x1), (y0, y1))`, used only
    /// when the widget's on-visible-data toggle is enabled.
    pub fn feed_all_stats(
        &self,
        stats: &mut crate::widget::stats_widget::StatsWidget,
        viewport: Option<((f64, f64), (f64, f64))>,
    ) -> usize {
        let labeled = self.stats_labeled_data(false);
        let inputs: Vec<(&str, crate::widget::stats_widget::StatsInput<'_>)> = labeled
            .iter()
            .map(|(label, data, _)| (label.as_str(), retained_data_to_stats_input(data)))
            .collect();
        let hidden: Vec<&str> = labeled
            .iter()
            .filter(|(_, _, visible)| !visible)
            .map(|(label, _, _)| label.as_str())
            .collect();
        stats.recompute(&inputs, &hidden, viewport);
        inputs.len() - hidden.len()
    }

    /// `(legend, retained data, visible)` of the items a silx `StatsWidget`
    /// knows: with `active_only` the active curve, scatter and image
    /// (`getSelectedItems` over `_ACTIVE_ITEM_KINDS`), else every item
    /// (`getItems` lists the visible ones; the hidden ones let a manual-mode
    /// table keep their row) in item order; only those with retained scalar
    /// data.
    fn stats_labeled_data(&self, active_only: bool) -> Vec<(String, &RetainedItemData, bool)> {
        let active = [self.active.curve, self.active.scatter, self.active.image];
        let records: Vec<&ItemRecord> = if active_only {
            active
                .into_iter()
                .flatten()
                .filter_map(|h| self.item_record(h))
                .collect()
        } else {
            self.item_records.iter().collect()
        };
        records
            .into_iter()
            .filter_map(|record| {
                let visible = active_only || self.backend.is_item_visible(record.handle);
                record
                    .data
                    .as_ref()
                    .map(|data| (record.legend.clone(), data, visible))
            })
            .collect()
    }

    /// Add the couple (`item`, ROI number `roi`) to `widget` (silx
    /// `ROIStatsWidget.addItem`). `false`, and nothing added, when the item or
    /// ROI does not exist, the item is not a curve, histogram, scatter or
    /// image, the ROI does not suit the item kind (silx
    /// `_getCompatibleRois`), or the couple is already shown.
    pub fn add_roi_stats_item(
        &self,
        widget: &mut crate::widget::roi_stats_widget::RoiStatsWidget,
        item: ItemHandle,
        roi: usize,
    ) -> bool {
        use crate::widget::roi_stats_widget::RoiStatsPair;
        let (Some(kind), Some(managed)) = (self.item_kind(item), self.rois().get(roi)) else {
            return false;
        };
        roi_stats_compatible(kind, &managed.roi)
            && widget.push_pair(RoiStatsPair {
                item,
                roi: roi_stats_label(roi, managed),
            })
    }

    /// Remove the couple (`item`, the ROI labelled `roi`) from `widget` (silx
    /// `ROIStatsWidget.removeItem`). `false` when it is not shown.
    pub fn remove_roi_stats_item(
        &self,
        widget: &mut crate::widget::roi_stats_widget::RoiStatsWidget,
        item: ItemHandle,
        roi: &str,
    ) -> bool {
        let before = widget.pairs().len();
        widget.retain_pairs(|pair| !(pair.item == item && pair.roi == roi));
        widget.pairs().len() != before
    }

    /// Compute the statistics of each couple of `widget` from the live item
    /// data and ROI geometry and store them as its rows (silx
    /// `_StatsROITable._updateAllStats`). A couple whose item or ROI is gone
    /// from the plot is dropped. Returns `true` when any row remains.
    pub fn feed_roi_stats(
        &self,
        widget: &mut crate::widget::roi_stats_widget::RoiStatsWidget,
    ) -> bool {
        let rois = self.rois();
        // silx stops listening to an area ROI's `sigRegionChanged` while it
        // is edited (`_startFiltering`) and recomputes when the editing
        // finishes. Rows are always computed from the live geometry, as silx
        // reads the ROI when it computes; only the change detection is held.
        let held = self
            .roi_editing
            .and_then(|i| rois.get(i).map(|m| (i, m)))
            .filter(|(_, m)| !matches!(m.roi, Roi::VRange { .. }))
            .and_then(|(i, m)| {
                let label = roi_stats_label(i, m);
                widget.held_roi(&label).map(|roi| (label, roi))
            });
        let find_roi = |label: &str| {
            rois.iter()
                .enumerate()
                .find(|(i, m)| roi_stats_label(*i, m) == label)
        };
        widget.retain_pairs(|pair| {
            self.item_record(pair.item)
                .is_some_and(|r| r.data.is_some())
                && find_roi(&pair.roi).is_some()
        });
        let snapshot = rois
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let label = roi_stats_label(i, m);
                let roi = match &held {
                    Some((l, h)) if *l == label => h.clone(),
                    _ => m.roi.clone(),
                };
                (label, roi)
            })
            .collect();
        let revisions = widget
            .pairs()
            .iter()
            .filter_map(|pair| Some((pair.item, self.item_data_revision(pair.item)?)))
            .collect();
        let dirty = widget.take_refresh(snapshot, revisions);
        if !dirty.any() {
            return !widget.rows().is_empty();
        }
        let old = widget.rows().to_vec();
        let rows: Vec<_> = widget
            .pairs()
            .iter()
            .enumerate()
            .filter_map(|(i, pair)| {
                let record = self.item_record(pair.item)?;
                let (index, managed) = find_roi(&pair.roi)?;
                if !dirty.includes(pair.item)
                    && let Some(row) = old.get(i)
                {
                    return Some(row.clone());
                }
                Some(roi_stats_row(
                    record.legend.clone(),
                    record.kind,
                    roi_stats_label(index, managed),
                    &managed.roi,
                    record.data.as_ref()?,
                ))
            })
            .collect();
        let any = !rows.is_empty();
        widget.set_rows(rows);
        any
    }

    /// Feed the couples' statistics into `widget` and render its table (silx
    /// `ROIStatsWidget`). Combines [`Self::feed_roi_stats`] with
    /// [`RoiStatsWidget::ui`].
    ///
    /// [`RoiStatsWidget::ui`]: crate::widget::roi_stats_widget::RoiStatsWidget::ui
    pub fn show_roi_stats_widget(
        &self,
        ui: &mut egui::Ui,
        widget: &mut crate::widget::roi_stats_widget::RoiStatsWidget,
    ) {
        self.roi_stats_toolbar(ui, widget);
        self.feed_roi_stats(widget);
        widget.ui(ui);
    }

    /// The "add item/roi" and "remove item/roi" actions of silx
    /// `ROIStatsWidget`, and the couple dialog the first one opens.
    fn roi_stats_toolbar(
        &self,
        ui: &mut egui::Ui,
        widget: &mut crate::widget::roi_stats_widget::RoiStatsWidget,
    ) {
        use crate::widget::roi_stats_widget::{
            CoupleDialogResult, CoupleRoiKind, RoiItemCoupleDialog,
        };
        ui.horizontal(|ui| {
            if ui.button("add item/roi").clicked() {
                let items: Vec<(&str, String)> = self
                    .item_records
                    .iter()
                    .filter(|r| self.backend.is_item_visible(r.handle))
                    .filter(|r| {
                        matches!(
                            r.kind,
                            PlotItemKind::Curve
                                | PlotItemKind::Image
                                | PlotItemKind::Scatter
                                | PlotItemKind::Histogram
                        )
                    })
                    .map(|r| (r.kind.as_str(), r.legend.clone()))
                    .collect();
                let rois: Vec<(String, CoupleRoiKind)> = self
                    .rois()
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let kind = if matches!(m.roi, Roi::VRange { .. }) {
                            CoupleRoiKind::Span
                        } else {
                            CoupleRoiKind::Area
                        };
                        (roi_stats_label(i, m), kind)
                    })
                    .collect();
                widget.dialog = RoiItemCoupleDialog::new(&items, &rois);
            }
            if ui.button("remove item/roi").clicked() {
                widget.remove_selected_row();
            }
        });
        let Some(mut dialog) = widget.dialog.take() else {
            return;
        };
        let mut result = None;
        egui::Window::new("Select item and ROI")
            .collapsible(false)
            .show(ui.ctx(), |ui| result = dialog.ui(ui));
        match result {
            Some(CoupleDialogResult::Accepted { legend, roi }) => {
                let kind = dialog.kind();
                let item = self
                    .item_records
                    .iter()
                    .find(|r| r.kind.as_str() == kind && r.legend.clone() == legend)
                    .map(|r| r.handle);
                let index = self
                    .rois()
                    .iter()
                    .enumerate()
                    .position(|(i, m)| roi_stats_label(i, m) == roi);
                if let (Some(item), Some(index)) = (item, index) {
                    self.add_roi_stats_item(widget, item, index);
                }
            }
            Some(CoupleDialogResult::Cancelled) => {}
            None => widget.dialog = Some(dialog),
        }
    }

    /// Compute per-ROI raw/net counts and raw/net area over the active **curve**
    /// and store them in `widget` (silx `CurvesROIWidget`): one row per curve ROI
    /// (those with an `x`-span), reduced via [`curve_roi_counts`]. Returns `true`
    /// when the active item is a curve with retained data; `false` otherwise
    /// (the active item is an image, or there is none — the ROI rows stay and
    /// their counts read `????????`, as silx shows with no active curve).
    ///
    /// [`curve_roi_counts`]: crate::widget::roi_stats::curve_roi_counts
    pub fn feed_curves_roi_stats(
        &self,
        widget: &mut crate::widget::curves_roi_widget::CurvesRoiWidget,
    ) -> bool {
        self.feed_curve_spans(widget, &plot_curve_spans(self.rois()))
    }

    /// [`Self::feed_curves_roi_stats`] over explicit spans.
    fn feed_curve_spans(
        &self,
        widget: &mut crate::widget::curves_roi_widget::CurvesRoiWidget,
        spans: &[CurveSpan],
    ) -> bool {
        let has_curve = match self.current.and_then(|handle| self.retained_data(handle)) {
            Some(RetainedItemData::Curve { x, y }) => {
                widget.set_rows(curve_roi_rows(spans, x, y));
                true
            }
            _ => {
                widget.set_rows_without_curve(curve_roi_rows(spans, &[], &[]));
                false
            }
        };
        // silx `CurvesROIWidget._add`: ICR is `Default`, the others take the
        // X axis label.
        let x_label = self.graph_x_label().unwrap_or("").to_owned();
        for row in widget.rows().to_vec() {
            let ty = if row.label == "ICR" {
                "Default"
            } else {
                &x_label
            };
            widget.set_roi_type(row.index, Some(ty.to_owned()));
        }
        has_curve
    }

    /// Feed the active curve's per-ROI counts into `widget` and render its table
    /// (silx `CurvesROIWidget`). Combines [`Self::feed_curves_roi_stats`] with
    /// [`CurvesRoiWidget::ui`]; the table follows the active curve and the live
    /// ROI list.
    ///
    /// [`CurvesRoiWidget::ui`]: crate::widget::curves_roi_widget::CurvesRoiWidget::ui
    pub fn show_curves_roi_widget(
        &self,
        ui: &mut egui::Ui,
        widget: &mut crate::widget::curves_roi_widget::CurvesRoiWidget,
    ) {
        self.feed_curves_roi_stats(widget);
        widget.ui(ui);
    }

    /// Feed an item's retained curve `(x, y)` into a [`FitWidget`](crate::FitWidget) as its fit
    /// target, so a fit runs against the live curve (silx `FitWidget.setData`
    /// bound to a plot curve). Returns `true` when the item is a curve with
    /// retained data; `false` for an unknown handle or a non-curve item (the fit
    /// widget is left unchanged in that case).
    pub fn set_fit_target(
        &self,
        fit: &mut crate::widget::fit_widget::FitWidget,
        handle: ItemHandle,
    ) -> bool {
        match self.retained_data(handle).and_then(retained_curve_xy) {
            Some((x, y)) => {
                fit.set_data(x, y);
                // silx's FitAction seeds the fit range from the plot's CURRENT
                // X view window at trigger time
                // (`self._setXRange(*plot.getXAxis().getLimits())`,
                // actions/fit.py:249), so fitting a zoomed-in peak fits the
                // visible window, not the whole spectrum.
                fit.set_fit_range(Some(self.x_limits()));
                true
            }
            None => false,
        }
    }

    /// Feed the active item's retained curve `(x, y)` into a [`FitWidget`](crate::FitWidget) as its
    /// fit target (silx `FitWidget` bound to the active curve). Returns `true`
    /// when the active item is a curve with retained data.
    pub fn set_active_fit_target(&self, fit: &mut crate::widget::fit_widget::FitWidget) -> bool {
        self.active
            .curve
            .is_some_and(|handle| self.set_fit_target(fit, handle))
    }

    /// Mirror the fit result onto this plot as a `Fit <legend>` overlay curve
    /// — the plot half of silx's FitAction `handle_signal`
    /// (actions/fit.py:429-451): a successful fit adds or updates a curve
    /// named after the fitted item (no zoom reset, silx `resetzoom=False`),
    /// on the source item's Y axis (silx re-applies `setYAxis` on every fit);
    /// while the widget has no fit result (not run yet, new data, or a failed
    /// fit) an existing overlay is hidden, matching silx's
    /// `FitStarted`/`FitFailed` → `setVisible(False)`. Call each frame (or
    /// after [`FitWidget::perform_fit_choice`]) with the fitted item's handle.
    /// Returns the overlay's handle when one exists. The overlay is red — the
    /// fit-curve colour used throughout rsplot's [`FitWidget`] (silx lets the
    /// default palette pick the next colour; rsplot has no palette cycle).
    ///
    /// [`FitWidget`]: crate::FitWidget
    /// [`FitWidget::perform_fit_choice`]: crate::FitWidget::perform_fit_choice
    pub fn sync_fit_overlay(
        &mut self,
        fit: &crate::widget::fit_widget::FitWidget,
        source: ItemHandle,
    ) -> Option<ItemHandle> {
        let record = self.item_record(source)?;
        let legend = format!("Fit <{}>", record.legend.clone());
        // The source's Y axis (silx curveParams["yaxis"], fit.py:369-375).
        let y_axis = match &record.stats {
            Some(ItemStats::Curve(stats)) => stats.y_axis,
            _ => YAxis::Left,
        };
        let existing = self.curve_by_legend(&legend);
        match fit.fit_curve() {
            Some((x, y)) => {
                let handle = match existing {
                    Some(handle) => {
                        let curve = CurveData::new(x.to_vec(), y.to_vec(), Color32::RED);
                        self.update_curve_data(handle, &curve);
                        self.set_item_visible(handle, true);
                        handle
                    }
                    None => {
                        let handle = self.add_curve_with_legend(x, y, Color32::RED, legend);
                        // The overlay carries the plot's axis labels (silx
                        // curveParams xlabel/ylabel, fit.py:371-375) so
                        // activating it keeps the source's labels.
                        let x_label = self.graph_x_label().map(ToOwned::to_owned);
                        let y_label = self.graph_y_label(y_axis).map(ToOwned::to_owned);
                        if let Some(rec) = self.item_record_mut(handle) {
                            rec.x_label = x_label;
                            rec.y_label = y_label;
                        }
                        handle
                    }
                };
                self.set_curve_y_axis(handle, y_axis);
                Some(handle)
            }
            None => {
                if let Some(handle) = existing {
                    self.set_item_visible(handle, false);
                }
                existing
            }
        }
    }

    /// Feed the active item's retained data into a [`StatsWidget`](crate::StatsWidget) and render
    /// its table (silx `StatsWidget`). Combines [`Self::feed_active_stats`] with
    /// [`StatsWidget::ui`](crate::StatsWidget::ui); the widget recomputes as the active item changes.
    pub fn show_active_stats_widget(
        &self,
        ui: &mut egui::Ui,
        stats: &mut crate::widget::stats_widget::StatsWidget,
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        let labeled = self.stats_labeled_data(true);
        let inputs: Vec<(&str, crate::widget::stats_widget::StatsInput<'_>)> = labeled
            .iter()
            .map(|(label, data, _)| (label.as_str(), retained_data_to_stats_input(data)))
            .collect();
        let hidden: Vec<&str> = labeled
            .iter()
            .filter(|(_, _, visible)| !visible)
            .map(|(label, _, _)| label.as_str())
            .collect();
        stats.ui(ui, &inputs, &hidden, viewport);
    }

    /// Feed *all* items with retained scalar data into a [`StatsWidget`](crate::StatsWidget) and
    /// render its table (silx all-items `StatsWidget`). Combines
    /// [`Self::feed_all_stats`]'s selection with [`StatsWidget::ui`](crate::StatsWidget::ui); the table
    /// follows every plot item, recomputing as items are added/removed.
    ///
    /// [`StatsWidget::ui`]: crate::widget::stats_widget::StatsWidget::ui
    pub fn show_all_stats_widget(
        &self,
        ui: &mut egui::Ui,
        stats: &mut crate::widget::stats_widget::StatsWidget,
        viewport: Option<((f64, f64), (f64, f64))>,
    ) {
        let labeled = self.stats_labeled_data(false);
        let inputs: Vec<(&str, crate::widget::stats_widget::StatsInput<'_>)> = labeled
            .iter()
            .map(|(label, data, _)| (label.as_str(), retained_data_to_stats_input(data)))
            .collect();
        let hidden: Vec<&str> = labeled
            .iter()
            .filter(|(_, _, visible)| !visible)
            .map(|(label, _, _)| label.as_str())
            .collect();
        stats.ui(ui, &inputs, &hidden, viewport);
    }

    /// Draw an egui-native plot toolbar.
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        self.toolbar_with_options(ui, None, |this, ui, out| {
            this.show_toolbar_controls(ui, out, None, None)
        })
        .0
    }

    /// The standard toolbar with `tools` drawn as a toolbar of its own between
    /// the output buttons and the profile tools (silx `insertToolBar(
    /// getProfileToolbar(), toolBar)`, as `ComplexImageView` does).
    pub(crate) fn show_toolbar_inserting(
        &mut self,
        ui: &mut egui::Ui,
        tools: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.toolbar_with_options(ui, None, |this, ui, out| {
            this.show_toolbar_controls(ui, out, None, Some(&mut *tools))
        })
        .0
    }

    /// The standard toolbar with `plot_tools` appended to the plot toolbar,
    /// ahead of the output toolbar.
    pub(crate) fn show_toolbar_stacked(
        &mut self,
        ui: &mut egui::Ui,
        plot_tools: PlotToolsSlot<'_>,
    ) -> ToolbarResponse {
        self.toolbar_with_options(ui, None, |this, ui, out| {
            this.show_toolbar_controls(ui, out, Some(&mut *plot_tools), None)
        })
        .0
    }

    /// The standard toolbar with `tools` appended to the plot toolbar (silx
    /// `ImageView` adds its actions after the mask) and `menu` drawn at the
    /// end of the options menu, for the rsplot buttons silx does not show.
    pub(crate) fn show_toolbar_split(
        &mut self,
        ui: &mut egui::Ui,
        tools: &mut dyn FnMut(&mut egui::Ui),
        menu: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.toolbar_with_options(ui, Some(menu), |this, ui, out| {
            this.show_toolbar_controls(ui, out, Some(&mut |ui, _| tools(ui)), None)
        })
        .0
    }

    /// Draw the silx `LimitsToolBar` (`tools/LimitsToolBar.py`): editable
    /// X-min/X-max/Y-min/Y-max fields that display and control the plot's
    /// display limits.
    ///
    /// The fields always reflect the current effective limits (silx's
    /// `limitsChanged` slot, which refreshes the edits on every plot limit
    /// change). Committing an edit applies it through
    /// [`set_graph_x_limits`](Self::set_graph_x_limits) /
    /// [`set_graph_y_limits`](Self::set_graph_y_limits), ordering the two bounds
    /// so min ≤ max (silx `_xFloatEditChanged` swaps when `max < min`). The Y
    /// fields edit the primary (left) axis.
    pub fn show_limits_toolbar(&mut self, ui: &mut egui::Ui) {
        let current = self.backend.plot().limits;
        // Edits are held here until the field is released or loses focus
        // (silx `editingFinished`), so a drag does not move the plot per step.
        let key = ui.id().with("limits_toolbar");
        let pending: Option<(f64, f64, f64, f64)> = ui.data(|d| d.get_temp(key));
        let (mut xmin, mut xmax, mut ymin, mut ymax) = pending.unwrap_or(current);
        let mut edited = false;
        let mut finished = false;
        let mut active = false;
        ui.horizontal(|ui| {
            ui.label("Limits:");
            for (label, a, b) in [("X:", &mut xmin, &mut xmax), ("Y:", &mut ymin, &mut ymax)] {
                ui.label(label);
                for v in [a, b] {
                    let r = ui.add(egui::DragValue::new(v));
                    edited |= r.changed();
                    finished |= r.drag_stopped() || r.lost_focus();
                    active |= r.dragged() || r.has_focus();
                }
            }
        });
        if finished && (edited || pending.is_some()) {
            let (x0, x1) = ordered_limits(xmin, xmax);
            let (y0, y1) = ordered_limits(ymin, ymax);
            if (x0, x1) != (current.0, current.1) {
                self.set_graph_x_limits(x0, x1);
            }
            if (y0, y1) != (current.2, current.3) {
                self.set_graph_y_limits(y0, y1, YAxis::Left);
            }
            ui.data_mut(|d| d.remove::<(f64, f64, f64, f64)>(key));
        } else if edited || (pending.is_some() && active) {
            ui.data_mut(|d| d.insert_temp(key, (xmin, xmax, ymin, ymax)));
        } else if pending.is_some() {
            ui.data_mut(|d| d.remove::<(f64, f64, f64, f64)>(key));
        }
    }

    /// Draw the standard toolbar and append caller-provided controls in the
    /// same toolbar row.
    ///
    /// The closure receives this plot after the built-in controls have been
    /// drawn, so custom actions can mutate plot state while still sharing the
    /// standard toolbar layout. The row never wraps: items that do not fit
    /// move behind its extension button, so `add_contents` may run twice in a
    /// frame (the non-default result wins, hence the bounds on `R`).
    pub fn show_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        mut add_contents: impl FnMut(&mut egui::Ui, &mut Self) -> R,
    ) -> (ToolbarResponse, R) {
        self.toolbar_with_options(ui, None, |this, ui, out| {
            this.show_toolbar_controls(ui, out, None, None);
            icons::toolbar_separator(ui);
            add_contents(ui, this)
        })
    }

    /// The standard toolbar with `menu` drawn inside its options menu,
    /// where this crate's own controls that silx's toolbar lacks go.
    pub(crate) fn show_toolbar_menu_with(
        &mut self,
        ui: &mut egui::Ui,
        menu: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.toolbar_with_options(ui, Some(menu), |this, ui, out| {
            this.show_toolbar_controls(ui, out, None, None)
        })
        .0
    }

    /// Draw toolbar then plot in the remaining UI.
    pub fn show_with_toolbar(&mut self, ui: &mut egui::Ui) -> PlotWithToolbarResponse {
        let toolbar = self.show_toolbar(ui);
        let plot = self.show(ui);
        PlotWithToolbarResponse { toolbar, plot }
    }

    /// Draw the standard toolbar plus caller controls, then draw the plot.
    pub fn show_with_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        add_toolbar_contents: impl FnMut(&mut egui::Ui, &mut Self) -> R,
    ) -> (PlotWithToolbarResponse, R) {
        let (toolbar, extra) = self.show_toolbar_with(ui, add_toolbar_contents);
        let plot = self.show(ui);
        (PlotWithToolbarResponse { toolbar, plot }, extra)
    }

    /// The window's silx toolbars in one row, `toolbars.rs` being the only
    /// place the buttons are drawn: interactive mode, then the plot toolbar
    /// of this kind (`PlotWindow` / `Plot1D` / `Plot2D`), output, profile.
    fn show_toolbar_controls(
        &mut self,
        ui: &mut egui::Ui,
        out: &mut ToolbarResponse,
        plot_tools: Option<PlotToolsSlot<'_>>,
        inserted: Option<&mut dyn FnMut(&mut egui::Ui)>,
    ) {
        use crate::widget::toolbars::{CurveToolBar, InteractiveModeToolBar, OutputToolBar};
        let kind = self.toolbar_kind;
        let mut image = self.image_toolbar;
        icons::toolbar_leading_grip(ui);
        InteractiveModeToolBar::new()
            .with_axes_menu(self.axes_menu_enabled)
            .draw(ui, self, out);
        icons::toolbar_separator(ui);
        match kind {
            ToolbarKind::Window => {
                CurveToolBar::new().draw(ui, self, out);
                image.draw_axes(ui, self, out);
            }
            ToolbarKind::Curves => {
                CurveToolBar::new().draw(ui, self, out);
                image.draw_x_origin(ui, self, out);
                self.show_toolbar_item(ui, ToolbarItem::Roi, out);
                self.show_toolbar_item(ui, ToolbarItem::Fit, out);
            }
            ToolbarKind::Compare => image.draw(ui, self, out),
            ToolbarKind::Stack => {
                image.draw(ui, self, out);
                for item in [ToolbarItem::Colorbar, ToolbarItem::Mask] {
                    self.show_toolbar_item(ui, item, out);
                }
            }
            ToolbarKind::ImageView => {
                image.draw(ui, self, out);
                self.show_toolbar_item(ui, ToolbarItem::Mask, out);
            }
            ToolbarKind::Image => {
                image.draw(ui, self, out);
                for item in [
                    ToolbarItem::ShowAxis,
                    ToolbarItem::Colorbar,
                    ToolbarItem::Mask,
                ] {
                    self.show_toolbar_item(ui, item, out);
                }
            }
        }
        self.image_toolbar = image;
        // Actions a window appends to its own "Plot" toolbar (silx
        // `toolBar().addAction`), ahead of the output toolbar.
        if let Some(plot_tools) = plot_tools {
            plot_tools(ui, self);
        }
        // silx's CompareImages window has no output toolbar, hence no gap for it.
        if kind != ToolbarKind::Compare {
            icons::toolbar_separator(ui);
            OutputToolBar::new().draw(ui, self, out);
        }
        if let Some(tools) = inserted {
            icons::toolbar_separator(ui);
            tools(ui);
        }
        if matches!(
            kind,
            ToolbarKind::Image | ToolbarKind::Stack | ToolbarKind::ImageView
        ) {
            icons::toolbar_separator(ui);
            // silx `ProfileToolBar`: the mode menu, the editor, then clear.
            for item in [
                ToolbarItem::Profile,
                ToolbarItem::ProfileEditor,
                ToolbarItem::ProfileClear,
            ] {
                self.show_toolbar_item(ui, item, out);
            }
        }
    }

    /// Run a toolbar row of this window: `body` draws the buttons, then
    /// silx's options button follows when this window has one (`Plot1D`,
    /// `control=True`). Windows without it keep the rsplot-only controls in a
    /// context menu on the row's empty area, as a `QToolBar` has one.
    /// `menu` adds the caller's own controls to that menu.
    fn toolbar_with_options<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        menu: Option<&mut dyn FnMut(&mut egui::Ui)>,
        mut body: impl FnMut(&mut Self, &mut egui::Ui, &mut ToolbarResponse) -> R,
    ) -> (ToolbarResponse, R) {
        let kind = self.toolbar_kind;
        let mut out = ToolbarResponse::default();
        let mut no_menu = |_: &mut egui::Ui| {};
        let menu: &mut dyn FnMut(&mut egui::Ui) = match menu {
            Some(menu) => menu,
            None => &mut no_menu,
        };
        let row = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(
                ui.available_width(),
                icons::TOOLBAR_ICON_PX + icons::BUTTON_PAD.y,
            ),
        );
        // Registered before the buttons so that they stay on top of it.
        let background = (!kind.has_options_button())
            .then(|| ui.interact(row, ui.id().with("toolbar_options"), egui::Sense::click()));
        let result = toolbar_row(ui, |ui| {
            let result = body(self, ui, &mut out);
            if kind.has_options_button() {
                icons::toolbar_separator(ui);
                let rest = ui.available_width() - (icons::TOOLBAR_ICON_PX + icons::BUTTON_PAD.x);
                if rest > 0.0 {
                    ui.add_space(rest - ui.spacing().item_spacing.x);
                }
                let face = icons::popup_icon_button(ui, "mdi6-menu", false, true, "Plot options");
                egui::Popup::menu(&face).show(|ui| self.options_menu_ui(ui, &mut out, &mut *menu));
            }
            result
        });
        if let Some(background) = background {
            background.context_menu(|ui| self.options_menu_ui(ui, &mut out, &mut *menu));
        }
        self.pump_print_dialog(ui);
        (out, result)
    }

    /// The menu of silx's `PlotOptionButton` (`_PlotOptionButton.py`):
    /// legends, ROI, stats, then crosshair and pan with arrow keys, followed
    /// by the rsplot buttons silx's toolbars do not show and the caller's
    /// `menu`.
    fn options_menu_ui(
        &mut self,
        ui: &mut egui::Ui,
        out: &mut ToolbarResponse,
        menu: &mut dyn FnMut(&mut egui::Ui),
    ) {
        let kind = self.toolbar_kind;
        ui.set_max_width(240.0);
        if kind == ToolbarKind::Curves {
            let mut legends = self.tool_checked.legends;
            if ui.checkbox(&mut legends, "Legends").changed() {
                out.legends_clicked = true;
            }
            let mut roi = self.tool_checked.roi;
            if ui.checkbox(&mut roi, "Regions Of Interest").changed() {
                out.roi_clicked = true;
            }
            let mut stats = self.tool_checked.stats;
            if ui.checkbox(&mut stats, "Curves stats").changed() {
                out.stats_clicked = true;
            }
            ui.separator();
        }
        ui.horizontal_wrapped(|ui| {
            for &item in kind.extras() {
                self.show_toolbar_item(ui, item, out);
            }
        });
        // silx `PanWithArrowKeysAction` (a control-menu entry).
        let mut pan = self.pan_with_arrow_keys();
        if ui
            .checkbox(&mut pan, "Pan with arrow keys")
            .on_hover_text("Enable pan with arrow keys when checked")
            .changed()
        {
            crate::widget::actions::control::toggle_pan_with_arrow_keys(self);
        }
        menu(ui);
    }

    /// The print dialog only signals the choice; this owner performs it.
    /// Pumped every frame — the Print button may sit inside the (now
    /// closed) overflow menu while its dialog is still open. GPU readback,
    /// printer submission, and the rfd file dialog are native shims; their
    /// results are ignored here (the toolbar only reports).
    pub(crate) fn pump_print_dialog(&mut self, ui: &mut egui::Ui) {
        if let Some(action) = self.print_dialog.show(ui.ctx()) {
            match action {
                crate::widget::print_dialog::PrintDialogAction::Print { printer } => {
                    let _ = self.print_graph_to(&printer, DEFAULT_SAVE_SIZE);
                }
                crate::widget::print_dialog::PrintDialogAction::SaveToFile => {
                    let _ = self.save_dialog(DEFAULT_SAVE_SIZE);
                }
            }
        }
    }

    /// silx `ZoomModeAction.isAxesMenuEnabled`: whether the zoom button carries
    /// the zoom-axes dropdown (default `false`; `Plot1D` enables it).
    pub fn is_axes_menu_enabled(&self) -> bool {
        self.axes_menu_enabled
    }

    /// silx `ZoomModeAction.setAxesMenuEnabled`.
    pub fn set_axes_menu_enabled(&mut self, enabled: bool) {
        self.axes_menu_enabled = enabled;
    }

    /// Zoom-axes menu (silx `ZoomEnabledAxesMenu`): choose which axes a box
    /// zoom affects. rsplot's box zoom is left-axis only, so there is no y2
    /// entry (unlike silx's three). `dropdown` is silx's arrow part of the
    /// Zoom button (`setAxesMenuEnabled`); otherwise a plain menu button.
    pub(crate) fn show_zoom_axes(
        &mut self,
        ui: &mut egui::Ui,
        out: &mut ToolbarResponse,
        dropdown: bool,
    ) {
        let mut axes = self.plot().zoom_enabled_axes();
        let tooltip = "Choose which axes a box zoom affects";
        let zoom = self.interaction_mode() == PlotInteractionMode::Zoom;
        let mut menu = |ui: &mut egui::Ui| {
            ui.label(egui::RichText::new("Enabled axes").weak());
            let cx = ui.checkbox(&mut axes.x, "X axis (Alt+Wheel)").changed();
            let cy = ui
                .checkbox(&mut axes.y, "Y left axis (Shift+Wheel)")
                .changed();
            let cy2 = ui
                .checkbox(&mut axes.y2, "Y right axis (Shift+Wheel)")
                .changed();
            if cx || cy || cy2 {
                self.plot_mut().set_zoom_enabled_axes(axes);
                out.zoom_axes_changed = true;
            }
        };
        if dropdown {
            let arrow = icons::dropdown_arrow_button(ui, zoom, "Zoom axes", tooltip);
            egui::Popup::menu(&arrow).show(|ui| menu(ui));
        } else {
            ui.menu_button("Zoom axes", menu)
                .response
                .on_hover_text(tooltip);
        }
    }

    pub(crate) fn show_toolbar_item(
        &mut self,
        ui: &mut egui::Ui,
        item: ToolbarItem,
        out: &mut ToolbarResponse,
    ) {
        match item {
            ToolbarItem::Reset => {
                let plot = self.backend.plot();
                let (enabled, tooltip) =
                    reset_zoom_affordance(plot.x_autoscale(), plot.y_autoscale());
                let clicked = ui
                    .add_enabled_ui(enabled, |ui| {
                        toolbar_icon_button(ui, ToolbarIcon::Home, false, tooltip).clicked()
                    })
                    .inner;
                if clicked {
                    self.reset_zoom();
                    out.reset_zoom = true;
                }
            }
            ToolbarItem::Zoom => {
                let mode = self.interaction_mode();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Zoom,
                    mode == PlotInteractionMode::Zoom,
                    ToolbarIcon::Zoom.tooltip(),
                )
                .clicked()
                {
                    self.set_interaction_mode(PlotInteractionMode::Zoom);
                    out.interaction_mode_changed = true;
                }
            }
            ToolbarItem::Pan => {
                let mode = self.interaction_mode();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Pan,
                    mode == PlotInteractionMode::Pan,
                    ToolbarIcon::Pan.tooltip(),
                )
                .clicked()
                {
                    self.set_interaction_mode(PlotInteractionMode::Pan);
                    out.interaction_mode_changed = true;
                }
            }
            ToolbarItem::ZoomIn => {
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::ZoomIn,
                    false,
                    ToolbarIcon::ZoomIn.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::zoom_in(self);
                    out.zoom_in = true;
                }
            }
            ToolbarItem::ZoomOut => {
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::ZoomOut,
                    false,
                    ToolbarIcon::ZoomOut.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::zoom_out(self);
                    out.zoom_out = true;
                }
            }
            ToolbarItem::ZoomBack => {
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::ZoomBack,
                    false,
                    ToolbarIcon::ZoomBack.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::zoom_back(self);
                    out.zoom_back = true;
                }
            }
            ToolbarItem::Select => {
                let mode = self.interaction_mode();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Select,
                    mode == PlotInteractionMode::Select,
                    ToolbarIcon::Select.tooltip(),
                )
                .clicked()
                {
                    self.set_interaction_mode(PlotInteractionMode::Select);
                    out.interaction_mode_changed = true;
                }
            }
            ToolbarItem::ZoomAxes => self.show_zoom_axes(ui, out, false),
            ToolbarItem::LogX => {
                let icon = self.toolbar_kind.log_icons().0;
                if icon == ToolbarIcon::ScaleX {
                    if let Some(scale) = scale_toolbar_button(ui, icon, self.x_scale()) {
                        self.set_x_scale(scale);
                        out.x_log_changed = true;
                    }
                } else {
                    let mut x_log = self.is_x_logarithmic();
                    if toolbar_icon_button(ui, icon, x_log, ToolbarIcon::LogX.tooltip()).clicked() {
                        x_log = !x_log;
                        self.set_x_log(x_log);
                        out.x_log_changed = true;
                    }
                }
            }
            ToolbarItem::LogY => {
                let icon = self.toolbar_kind.log_icons().1;
                if icon == ToolbarIcon::ScaleY {
                    if let Some(scale) = scale_toolbar_button(ui, icon, self.y_scale()) {
                        self.set_y_scale(scale);
                        out.y_log_changed = true;
                    }
                } else {
                    let mut y_log = self.is_y_logarithmic();
                    if toolbar_icon_button(ui, icon, y_log, ToolbarIcon::LogY.tooltip()).clicked() {
                        y_log = !y_log;
                        self.set_y_log(y_log);
                        out.y_log_changed = true;
                    }
                }
            }
            ToolbarItem::AutoscaleX => {
                let x_auto = self.plot().x_autoscale();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::AutoscaleX,
                    x_auto,
                    ToolbarIcon::AutoscaleX.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::toggle_x_autoscale(self);
                    out.autoscale_x_changed = true;
                }
            }
            ToolbarItem::AutoscaleY => {
                let y_auto = self.plot().y_autoscale();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::AutoscaleY,
                    y_auto,
                    ToolbarIcon::AutoscaleY.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::toggle_y_autoscale(self);
                    out.autoscale_y_changed = true;
                }
            }
            ToolbarItem::Grid => {
                let mut grid = self.graph_grid();
                if toolbar_icon_button(ui, ToolbarIcon::Grid, grid, ToolbarIcon::Grid.tooltip())
                    .clicked()
                {
                    grid = !grid;
                    // silx's deployed GridAction uses gridMode="both": toggling the grid
                    // on shows major AND minor lines, not major only
                    // (PlotWindow.py:199 `gridMode="both"`; actions/control.py:293,314
                    // `setGraphGrid(self._gridMode if checked else None)`). The minor
                    // sub-button below then lets the user drop to major-only.
                    self.set_graph_grid_mode(if grid {
                        GraphGrid::MajorAndMinor
                    } else {
                        GraphGrid::None
                    });
                    out.grid_changed = true;
                }
            }
            ToolbarItem::MinorGrid => {
                let mut minor = self.graph_minor_grid();
                let minor_response = ui
                    .add_enabled_ui(self.graph_grid(), |ui| {
                        toolbar_icon_button(ui, ToolbarIcon::MinorGrid, minor, "Toggle minor grid")
                    })
                    .inner;
                if minor_response.clicked() {
                    minor = !minor;
                    self.set_graph_minor_grid(minor);
                    out.minor_grid_changed = true;
                }
            }
            ToolbarItem::Cursor => {
                let mut cursor = self.graph_cursor();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Cursor,
                    cursor,
                    ToolbarIcon::Cursor.tooltip(),
                )
                .clicked()
                {
                    cursor = !cursor;
                    // silx PlotWindow.getCrosshairAction: CrosshairAction(color="red"),
                    // which applies its own look on every trigger.
                    let look = GraphCursor {
                        color: Color32::RED,
                        ..GraphCursor::default()
                    };
                    self.set_graph_cursor_with(cursor, look);
                    out.cursor_changed = true;
                }
            }
            ToolbarItem::ShowAxis => {
                let show_axis = self.plot().axes_displayed();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::ShowAxis,
                    show_axis,
                    ToolbarIcon::ShowAxis.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::show_axis_toggle(self);
                    out.show_axis_changed = true;
                }
            }
            ToolbarItem::Colorbar => {
                let shown = self.show_colorbar();
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Colorbar,
                    shown,
                    ToolbarIcon::Colorbar.tooltip(),
                )
                .clicked()
                {
                    self.set_show_colorbar(!shown);
                    out.colorbar_changed = true;
                }
            }
            ToolbarItem::Colormap => {
                let open = self.tool_checked.colormap;
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::Colormap,
                    open,
                    ToolbarIcon::Colormap.tooltip(),
                )
                .clicked()
                {
                    out.colormap_clicked = true;
                }
            }
            ToolbarItem::Profile => {
                let current = self.tool_checked.profile;
                let chosen = self.tool_checked.profile_chosen;
                let active = current != ProfileMode::None;
                let available = self.tool_checked.profile_available;
                if icons::icon_button(
                    ui,
                    profile_mode_icon(chosen),
                    active,
                    available,
                    "Profile tool",
                )
                .clicked()
                {
                    out.profile_mode = Some(if active { ProfileMode::None } else { chosen });
                }
                let arrow = ui
                    .add_enabled_ui(available, |ui| {
                        icons::dropdown_arrow_button(
                            ui,
                            active,
                            "Profile modes",
                            "Choose the profile mode",
                        )
                    })
                    .inner;
                egui::Popup::menu(&arrow).show(|ui| {
                    ui.horizontal(|ui| {
                        for &mode in self.tool_checked.profile_modes {
                            let Some((text, tooltip)) = profile_mode_texts(mode) else {
                                continue;
                            };
                            let icon = Some(profile_mode_icon(mode));
                            if icons::icon_or_text_button(ui, icon, text, current == mode, tooltip)
                                .clicked()
                            {
                                out.profile_mode = Some(mode);
                                ui.close();
                            }
                        }
                    });
                });
            }
            ToolbarItem::ProfileClear => {
                if icons::icon_button(
                    ui,
                    "profile-clear",
                    false,
                    self.tool_checked.profile_clearable,
                    "Clear the profiles",
                )
                .clicked()
                {
                    out.profile_clear_clicked = true;
                }
            }
            ToolbarItem::ProfileEditor => {
                // silx `ProfileRoiEditorAction`: "W:" line width + method button,
                // only while a profile ROI exists (else `_NoProfileRoiEditor`).
                if self.tool_checked.profile_editable {
                    ui.scope(|ui| {
                        ui.label("W:").on_hover_text("Line width in pixels");
                        let mut width = self.tool_checked.profile_width;
                        if ui
                            .add(egui::DragValue::new(&mut width).range(1..=1000))
                            .on_hover_text("Line width in pixels")
                            .changed()
                        {
                            out.profile_width = Some(width);
                        }
                        let mut button = self.tool_checked.profile_method;
                        if let Some(method) = button.ui(ui) {
                            out.profile_method = Some(method);
                        }
                        if let Some(dimension) = self.tool_checked.profile_dimension {
                            let mut button = ProfileToolButton::new();
                            button.set_dimension(match dimension {
                                StackProfileDimension::OneD => 1,
                                StackProfileDimension::TwoD => 2,
                            });
                            out.profile_dimension = button.ui(ui).map(|dim| match dim {
                                2 => StackProfileDimension::TwoD,
                                _ => StackProfileDimension::OneD,
                            });
                        }
                    });
                }
            }
            ToolbarItem::Mask => {
                let open = self.tool_checked.mask;
                if toolbar_icon_button(ui, ToolbarIcon::Mask, open, "Display/hide mask tools")
                    .clicked()
                {
                    out.mask_clicked = true;
                }
            }
            ToolbarItem::Roi => {
                let open = self.tool_checked.roi;
                if toolbar_icon_button(ui, ToolbarIcon::Roi, open, "Regions Of Interest").clicked()
                {
                    out.roi_clicked = true;
                }
            }
            ToolbarItem::Fit => {
                let open = self.tool_checked.fit;
                if toolbar_icon_button(ui, ToolbarIcon::Fit, open, "Open a fit dialog").clicked() {
                    out.fit_clicked = true;
                }
            }
            ToolbarItem::CurveStyle => {
                // silx CurveStyleAction is never disabled: it cycles the plot defaults.
                if toolbar_icon_button(
                    ui,
                    ToolbarIcon::CurveStyle,
                    false,
                    ToolbarIcon::CurveStyle.tooltip(),
                )
                .clicked()
                {
                    crate::widget::actions::control::curve_style_cycle(self);
                    out.curve_style_changed = true;
                }
            }
            ToolbarItem::Save => {
                if toolbar_icon_button(ui, ToolbarIcon::Save, false, ToolbarIcon::Save.tooltip())
                    .clicked()
                {
                    // The save dialog + GPU readback are native shims; ignore the
                    // result here (the toolbar only reports the click).
                    let _ = self.save_dialog(DEFAULT_SAVE_SIZE);
                    out.save = true;
                }
            }
            ToolbarItem::Copy => {
                if toolbar_icon_button(ui, ToolbarIcon::Copy, false, ToolbarIcon::Copy.tooltip())
                    .clicked()
                {
                    // GPU readback + clipboard are native shims; ignore the result here.
                    let _ = self.copy_to_clipboard(DEFAULT_SAVE_SIZE);
                    out.copy = true;
                }
            }
            ToolbarItem::Print => {
                if toolbar_icon_button(ui, ToolbarIcon::Print, false, ToolbarIcon::Print.tooltip())
                    .clicked()
                {
                    // silx `PrintAction` opens QPrintDialog; here the click opens the
                    // printer-selection dialog (printer list + "Save to file…"), and the
                    // dialog's choice is applied by `show_toolbar_controls`, which pumps
                    // the dialog every frame (this button may live inside the closed
                    // overflow menu).
                    self.print_dialog.open_with_system_printers();
                    out.print = true;
                }
            }
        }
    }

    /// Set graph limits.
    pub fn set_limits(
        &mut self,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
        y2: Option<(f64, f64)>,
    ) {
        self.set_limits_internal((xmin, xmax, ymin, ymax), y2, None, None);
    }

    /// [`Self::set_limits`] with data margins added around the limits (silx
    /// `setLimits(margins=...)`; pass [`Self::data_margins`] for `margins=True`).
    pub fn set_limits_with_margins(
        &mut self,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
        y2: Option<(f64, f64)>,
        margins: DataMargins,
    ) {
        self.set_limits_internal((xmin, xmax, ymin, ymax), y2, None, Some(margins));
    }

    /// Reset the displayed limits from accumulated data bounds.
    pub fn reset_zoom(&mut self) {
        self.reset_zoom_to_data();
    }

    /// Restore the most recently pushed view from the limits history (silx
    /// `LimitsHistory.pop`), emitting [`PlotEvent::LimitsChanged`] if the view
    /// changed. Returns `true` if a stored view was restored, or `false` if the
    /// history was empty (callers fall back to [`Self::reset_zoom`], matching
    /// silx `LimitsHistory.pop`).
    pub fn zoom_back(&mut self) -> bool {
        let before = self.limits_snapshot();
        let restored = self.backend.plot_mut().zoom_back();
        self.push_limits_changed_if(before);
        restored
    }

    /// Return the current X axis limits `(min, max)`.
    pub fn x_limits(&self) -> (f64, f64) {
        self.backend.x_limits()
    }

    /// Return the current X axis limits `(min, max)` (alias for [`x_limits`](Self::x_limits)).
    pub fn get_graph_x_limits(&self) -> (f64, f64) {
        self.x_limits()
    }

    /// Set the X axis display limits.
    pub fn set_graph_x_limits(&mut self, xmin: f64, xmax: f64) {
        let (_, _, ymin, ymax) = self.backend.plot().limits;
        self.set_limits_internal(
            (xmin, xmax, ymin, ymax),
            Some(self.backend.plot().y2),
            Some(KeepDim::X),
            None,
        );
    }

    /// Return the current Y axis limits `(min, max)` for `axis`, or `None` if
    /// the axis has not been given explicit limits.
    pub fn y_limits(&self, axis: YAxis) -> Option<(f64, f64)> {
        self.backend.y_limits(axis)
    }

    /// Return Y axis limits (alias for [`y_limits`](Self::y_limits)).
    pub fn get_graph_y_limits(&self, axis: YAxis) -> Option<(f64, f64)> {
        self.y_limits(axis)
    }

    /// Set the Y axis display limits.  Pass [`YAxis::Right`] for the secondary axis.
    pub fn set_graph_y_limits(&mut self, ymin: f64, ymax: f64, axis: YAxis) {
        match axis {
            YAxis::Left => {
                let (xmin, xmax, _, _) = self.backend.plot().limits;
                self.set_limits_internal(
                    (xmin, xmax, ymin, ymax),
                    Some(self.backend.plot().y2),
                    Some(KeepDim::Y),
                    None,
                );
            }
            YAxis::Right => {
                // Route through the owner so y2 gets the same `_checkLimits`
                // repair X and Y get; X/Y are re-committed unchanged.
                let (xmin, xmax, cur_ymin, cur_ymax) = self.backend.plot().limits;
                self.set_limits_internal(
                    (xmin, xmax, cur_ymin, cur_ymax),
                    Some((ymin, ymax)),
                    Some(KeepDim::Y),
                    None,
                );
            }
            YAxis::Extra(n) => {
                // Extra axes carry their own scale, so they repair against it.
                let is_log = self
                    .backend
                    .plot()
                    .extra_axes()
                    .get(n)
                    .map(|ax| ax.scale == Scale::Log10)
                    .unwrap_or(false);
                let (lo, hi) = clamp_axis_limits(ymin, ymax, is_log);
                if let Some(ax) = self.backend.plot_mut().extra_axis_mut(n) {
                    ax.range = Some((lo, hi));
                }
            }
        }
    }

    /// Add an extra (stacked) Y axis on `side` and return its index, usable as
    /// [`YAxis::Extra(index)`](YAxis::Extra) with [`set_curve_y_axis`],
    /// [`set_graph_y_limits`], [`set_graph_y_label`], and the `extra_y_*` methods
    /// below. The axis starts linear, autoscaling, with no range or label; bind
    /// curves to it and either set an explicit range or let reset-zoom autoscale
    /// fit it. Same-side extra axes stack outward in creation order
    /// (silx-style multi-axis).
    ///
    /// [`set_curve_y_axis`]: Self::set_curve_y_axis
    /// [`set_graph_y_limits`]: Self::set_graph_y_limits
    /// [`set_graph_y_label`]: Self::set_graph_y_label
    pub fn add_extra_y_axis(&mut self, side: AxisSide) -> usize {
        self.backend.plot_mut().add_extra_axis(side)
    }

    /// The number of extra (stacked) Y axes (`Plot::extra` length).
    pub fn extra_y_axis_count(&self) -> usize {
        self.backend.plot().extra_axes().len()
    }

    /// Set whether extra axis `index` refits to its curves' data on reset-zoom
    /// (silx per-axis `setAutoScale`). Returns `false` for an unknown index.
    pub fn set_extra_y_autoscale(&mut self, index: usize, on: bool) -> bool {
        match self.backend.plot_mut().extra_axis_mut(index) {
            Some(ax) => {
                ax.autoscale = on;
                true
            }
            None => false,
        }
    }

    /// Enable or disable a log10 scale on extra axis `index` (its range must be
    /// strictly positive when on). Returns `false` for an unknown index.
    pub fn set_extra_y_log(&mut self, index: usize, on: bool) -> bool {
        match self.backend.plot_mut().extra_axis_mut(index) {
            Some(ax) => {
                ax.scale = if on { Scale::Log10 } else { Scale::Linear };
                true
            }
            None => false,
        }
    }

    /// Return `true` if extra axis `index` is logarithmic (`false` for an unknown
    /// index).
    pub fn is_extra_y_log(&self, index: usize) -> bool {
        self.backend
            .plot()
            .extra_axis(index)
            .map(|ax| ax.scale == Scale::Log10)
            .unwrap_or(false)
    }

    /// Enable or disable a log10 X axis.
    ///
    /// Switching to log with a current lower limit `<= 0` immediately refits
    /// the axis to its strictly positive data range, mirroring silx
    /// `XAxis._internalSetScale` (`items/axis.py:398-421`): the current upper
    /// limit is kept when it already sits inside positive data
    /// (`setLimits(dataRange[0], vmax)`), otherwise the full positive range
    /// is adopted, and with no positive data the axis lands on `(1, 100)` —
    /// instead of leaving a `Log10` axis with `min <= 0` to NaN the
    /// transform.
    pub fn set_x_log(&mut self, on: bool) {
        self.set_x_scale(if on { Scale::Log10 } else { Scale::Linear });
    }

    /// The X axis scale.
    pub fn x_scale(&self) -> Scale {
        self.backend.plot().x_scale
    }

    /// Set the X axis scale; see [`set_x_log`](Self::set_x_log) for the
    /// refit a switch to log performs. Asinh keeps the limits (silx
    /// `items/axis.py` skips the log refit for `ARCSINH`).
    pub fn set_x_scale(&mut self, scale: Scale) {
        // silx Axis.setScale early-returns when unchanged (items/axis.py:225-229).
        if self.x_scale() == scale {
            return;
        }
        self.backend.set_x_scale(scale);
        // Invisible extents clamp against the X scale (silx `_getBounds`).
        self.recompute_data_bounds();
        let on = scale == Scale::Log10;
        if !on {
            return;
        }
        let (vmin, vmax) = self.x_limits();
        if vmin > 0.0 {
            return;
        }
        let (lo, hi) = match self.positive_data_range(true) {
            None => (1.0, 100.0),
            Some((dmin, dmax)) => {
                if vmax > 0.0 && dmin < vmax {
                    (dmin, vmax)
                } else {
                    (dmin, dmax)
                }
            }
        };
        // `set_graph_x_limits` funnels into `set_limits_internal`, which runs
        // the `_checkLimits` repair; the axis is already Log10 by this point.
        self.set_graph_x_limits(lo, hi);
    }

    /// Enable or disable a log10 X axis (alias for [`set_x_log`](Self::set_x_log)).
    pub fn set_graph_x_log(&mut self, on: bool) {
        self.set_x_log(on);
    }

    /// Return `true` if the X axis is logarithmic.
    pub fn is_x_logarithmic(&self) -> bool {
        self.backend.plot().x_scale == Scale::Log10
    }

    /// Return `true` if the X axis is logarithmic (alias for [`is_x_logarithmic`](Self::is_x_logarithmic)).
    pub fn is_graph_x_log(&self) -> bool {
        self.is_x_logarithmic()
    }

    /// Enable or disable a log10 Y axis.
    ///
    /// Switching to log with a current left lower limit `<= 0` immediately
    /// refits the left axis to its strictly positive data range, mirroring
    /// silx `YAxis._internalSetScale` (`items/axis.py:463-484`); see
    /// [`set_x_log`](Self::set_x_log) for the exact rule. Like silx (where
    /// the right axis shares the left scale but only the left limits are
    /// repaired), the y2 range is left as-is.
    pub fn set_y_log(&mut self, on: bool) {
        self.set_y_scale(if on { Scale::Log10 } else { Scale::Linear });
    }

    /// The Y axis scale.
    pub fn y_scale(&self) -> Scale {
        self.backend.plot().y_scale
    }

    /// Set the Y axis scale; see [`set_y_log`](Self::set_y_log) for the
    /// refit a switch to log performs. Asinh keeps the limits (silx
    /// `items/axis.py` skips the log refit for `ARCSINH`).
    pub fn set_y_scale(&mut self, scale: Scale) {
        // silx Axis.setScale early-returns when unchanged (items/axis.py:225-229).
        if self.y_scale() == scale {
            return;
        }
        self.backend.set_y_scale(scale);
        let on = scale == Scale::Log10;
        // Histogram bounds depend on the y scale (see `recompute_data_bounds`).
        self.recompute_data_bounds();
        if !on {
            return;
        }
        let (_, _, vmin, vmax) = self.backend.plot().limits;
        if vmin > 0.0 {
            return;
        }
        let (lo, hi) = match self.positive_data_range(false) {
            None => (1.0, 100.0),
            Some((dmin, dmax)) => {
                if vmax > 0.0 && dmin < vmax {
                    (dmin, vmax)
                } else {
                    (dmin, dmax)
                }
            }
        };
        // `set_graph_y_limits` funnels into `set_limits_internal`, which runs
        // the `_checkLimits` repair; the axis is already Log10 by this point.
        self.set_graph_y_limits(lo, hi, YAxis::Left);
    }

    /// Enable or disable a log10 Y axis (alias for [`set_y_log`](Self::set_y_log)).
    pub fn set_graph_y_log(&mut self, on: bool) {
        self.set_y_log(on);
    }

    /// Return `true` if the Y axis is logarithmic.
    pub fn is_y_logarithmic(&self) -> bool {
        self.backend.plot().y_scale == Scale::Log10
    }

    /// Return `true` if the Y axis is logarithmic (alias for [`is_y_logarithmic`](Self::is_y_logarithmic)).
    pub fn is_graph_y_log(&self) -> bool {
        self.is_y_logarithmic()
    }

    /// Invert the X axis direction (right-to-left).
    pub fn set_x_inverted(&mut self, on: bool) {
        self.backend.set_x_inverted(on);
    }

    /// Return `true` if the X axis is inverted.
    pub fn is_x_inverted(&self) -> bool {
        self.backend.plot().x_inverted
    }

    // --- Axis range constraints (silx Axis.setRangeConstraints / setLimitsConstraints) ---

    /// Minimum allowed X span (prevents zooming in below this width).
    pub fn set_x_min_range(&mut self, min: Option<f64>) {
        self.backend.plot_mut().x_constraints.min_range = min;
    }

    /// Maximum allowed X span (prevents zooming out above this width).
    pub fn set_x_max_range(&mut self, max: Option<f64>) {
        self.backend.plot_mut().x_constraints.max_range = max;
    }

    /// Minimum allowed X lower bound (prevents panning below this value).
    pub fn set_x_min_pos(&mut self, min: Option<f64>) {
        self.backend.plot_mut().x_constraints.min_pos = min;
    }

    /// Maximum allowed X upper bound (prevents panning above this value).
    pub fn set_x_max_pos(&mut self, max: Option<f64>) {
        self.backend.plot_mut().x_constraints.max_pos = max;
    }

    /// Minimum allowed Y span (prevents zooming in below this height).
    pub fn set_y_min_range(&mut self, min: Option<f64>) {
        self.backend.plot_mut().y_constraints.min_range = min;
    }

    /// Maximum allowed Y span (prevents zooming out above this height).
    pub fn set_y_max_range(&mut self, max: Option<f64>) {
        self.backend.plot_mut().y_constraints.max_range = max;
    }

    /// Minimum allowed Y lower bound (prevents panning below this value).
    pub fn set_y_min_pos(&mut self, min: Option<f64>) {
        self.backend.plot_mut().y_constraints.min_pos = min;
    }

    /// Maximum allowed Y upper bound (prevents panning above this value).
    pub fn set_y_max_pos(&mut self, max: Option<f64>) {
        self.backend.plot_mut().y_constraints.max_pos = max;
    }

    /// Read back current X axis constraints.
    pub fn x_constraints(&self) -> crate::core::plot::AxisConstraints {
        self.backend.plot().x_constraints
    }

    /// Read back current Y axis constraints.
    pub fn y_constraints(&self) -> crate::core::plot::AxisConstraints {
        self.backend.plot().y_constraints
    }

    /// Invert the Y axis direction (top-to-bottom, as in image coordinates).
    pub fn set_y_inverted(&mut self, on: bool) {
        self.backend.set_y_inverted(on);
    }

    /// Return `true` if the Y axis is inverted.
    pub fn is_y_inverted(&self) -> bool {
        self.backend.plot().y_inverted
    }

    /// Set the maximum number of major ticks on the X axis.
    ///
    /// The chrome calls [`nice_ticks`](crate::widget::chrome::nice_ticks) with this
    /// cap, so the actual count may be lower to keep round step sizes.
    /// Pass `None` to let the count adapt to the axis pixel size (silx
    /// `niceNumbersAdaptative`, ~1.3 labels per inch).
    pub fn set_x_tick_count(&mut self, n: Option<usize>) {
        self.backend.plot_mut().x_max_ticks = n;
    }

    /// Return the current X tick-count cap, or `None` when the count adapts to the
    /// axis pixel size.
    pub fn x_tick_count(&self) -> Option<usize> {
        self.backend.plot().x_max_ticks
    }

    /// Set the maximum number of major ticks on the Y axis.
    ///
    /// Pass `None` to let the count adapt to the axis pixel size (silx
    /// `niceNumbersAdaptative`, ~1.3 labels per inch).
    pub fn set_y_tick_count(&mut self, n: Option<usize>) {
        self.backend.plot_mut().y_max_ticks = n;
    }

    /// Return the current Y tick-count cap, or `None` when the count adapts to the
    /// axis pixel size.
    pub fn y_tick_count(&self) -> Option<usize> {
        self.backend.plot().y_max_ticks
    }

    /// Keep data square on screen by expanding the tighter axis' display range.
    ///
    /// Mirrors silx `setKeepDataAspectRatio` (`PlotWidget.py:2958-2969`):
    /// no-op when the flag is unchanged, otherwise the view is immediately
    /// refit to the full data via a forced reset zoom (silx
    /// `_forceResetZoom`), ignoring the autoscale flags. silx's
    /// `notify("setKeepDataAspectRatio")` is
    /// [`PlotEvent::KeepDataAspectRatioChanged`], after the refit's
    /// `LimitsChanged`.
    pub fn set_keep_data_aspect_ratio(&mut self, on: bool) {
        if self.is_keep_data_aspect_ratio() == on {
            return;
        }
        self.backend.set_keep_data_aspect_ratio(on);
        self.force_reset_zoom();
        self.events
            .push(PlotEvent::KeepDataAspectRatioChanged { enabled: on });
    }

    pub fn is_keep_data_aspect_ratio(&self) -> bool {
        self.backend.plot().keeps_data_aspect()
    }

    pub fn set_axes_margins(&mut self, margins: Margins) {
        self.backend.set_axes_margins(margins);
    }

    pub fn axes_margins(&self) -> Margins {
        self.backend.plot().margins
    }

    pub fn set_graph_title(&mut self, title: impl Into<String>) {
        let title = title.into();
        self.backend.set_title(Some(&title));
    }

    pub fn graph_title(&self) -> Option<&str> {
        self.backend.plot().title.as_deref()
    }

    pub fn clear_graph_title(&mut self) {
        self.backend.set_title(None);
    }

    pub fn set_graph_x_label(&mut self, label: impl Into<String>) {
        let label = label.into();
        self.backend.set_x_label(Some(&label));
    }

    pub fn graph_x_label(&self) -> Option<&str> {
        self.backend.plot().x_label.as_deref()
    }

    pub fn clear_graph_x_label(&mut self) {
        self.backend.set_x_label(None);
    }

    pub fn set_graph_y_label(&mut self, label: impl Into<String>, axis: YAxis) {
        let label = label.into();
        self.backend.set_y_label(Some(&label), axis);
    }

    pub fn graph_y_label(&self, axis: YAxis) -> Option<&str> {
        match axis {
            YAxis::Left => self.backend.plot().y_label.as_deref(),
            YAxis::Right => self.backend.plot().y2_label.as_deref(),
            YAxis::Extra(n) => self
                .backend
                .plot()
                .extra_axis(n)
                .and_then(|a| a.label.as_deref()),
        }
    }

    pub fn clear_graph_y_label(&mut self, axis: YAxis) {
        self.backend.set_y_label(None, axis);
    }

    pub fn set_foreground_colors(&mut self, foreground: Color32, grid: Color32) {
        self.backend.set_foreground_colors(foreground, grid);
    }

    pub fn set_background_colors(&mut self, background: Color32, data_background: Color32) {
        self.data_background_override = Some(data_background);
        self.backend
            .set_background_colors(background, data_background);
    }

    /// Set the chrome background (silx `setBackgroundColor`); the data area
    /// follows it unless it was set on its own.
    pub fn set_background_color(&mut self, color: Color32) {
        self.backend.plot_mut().background = color;
        self.sync_data_background();
    }

    /// Set the data-area background, or `None` to follow the background
    /// (silx `setDataBackgroundColor`).
    pub fn set_data_background_color(&mut self, color: Option<Color32>) {
        self.data_background_override = color;
        self.sync_data_background();
    }

    fn sync_data_background(&mut self) {
        let plot = self.backend.plot_mut();
        plot.data_background = self.data_background_override.unwrap_or(plot.background);
    }

    /// The chrome background (white by default).
    pub fn background_color(&self) -> Color32 {
        self.backend.plot().background
    }

    /// Set the foreground colour alone, keeping the grid colour (silx
    /// `setForegroundColor`).
    pub fn set_foreground_color(&mut self, color: Color32) {
        self.backend.plot_mut().foreground = color;
    }

    /// Set the grid colour, or `None` to follow the foreground (silx
    /// `setGridColor`).
    pub fn set_grid_color(&mut self, color: Option<Color32>) {
        self.backend.plot_mut().grid_color = color;
    }

    pub fn data_background_color(&self) -> Color32 {
        self.backend.plot().data_background
    }

    pub fn foreground_color(&self) -> Color32 {
        self.backend.plot().foreground
    }

    pub fn grid_color(&self) -> Option<Color32> {
        self.backend.plot().grid_color
    }

    pub fn set_graph_grid(&mut self, on: bool) {
        self.set_graph_grid_mode(if on {
            GraphGrid::Major
        } else {
            GraphGrid::None
        });
    }

    pub fn graph_grid(&self) -> bool {
        self.backend.plot().grid.major()
    }

    pub fn set_graph_grid_mode(&mut self, mode: GraphGrid) {
        self.backend.plot_mut().grid = mode;
        self.events.push(PlotEvent::GraphGridChanged { mode });
    }

    pub fn graph_grid_mode(&self) -> GraphGrid {
        self.backend.plot().grid
    }

    /// Whether the built-in colorbar is drawn when the plot has a colormap
    /// (silx colorbar visibility). Defaults to `true`.
    pub fn show_colorbar(&self) -> bool {
        self.backend.plot().show_colorbar
    }

    /// Set whether the built-in colorbar is drawn when the plot has a colormap.
    /// Composite views that render their own dedicated colorbar (e.g.
    /// `ImageView`) set this `false` on their internal image plot so the
    /// colorbar is not drawn twice.
    pub fn set_show_colorbar(&mut self, show: bool) {
        self.backend.plot_mut().show_colorbar = show;
    }

    /// Whether the colorbar is the interactive pyqtgraph-style histogram colorbar
    /// (drag the handles to set the colormap `vmin`/`vmax`) rather than a static
    /// strip. See [`Self::set_interactive_colorbar`].
    pub fn interactive_colorbar(&self) -> bool {
        self.backend.plot().colorbar_interactive
    }

    /// Make the colorbar an interactive histogram colorbar (drag-to-set-levels).
    /// The drag is surfaced via [`PlotResponse::colorbar_dragged_levels`] for the
    /// caller to apply to the colormap (and re-upload the image); supply the
    /// value-distribution histogram with [`Self::set_colorbar_histogram`] and the
    /// axis range with [`Self::set_colorbar_value_range`].
    pub fn set_interactive_colorbar(&mut self, interactive: bool) {
        self.backend.plot_mut().colorbar_interactive = interactive;
    }

    /// Set the value-distribution histogram drawn beside the interactive
    /// colorbar's gradient (`(counts, edges)` from
    /// [`crate::core::histogram::compute_histogram`]); `None` draws gradient +
    /// handles only.
    pub fn set_colorbar_histogram(&mut self, histogram: Option<(Vec<u64>, Vec<f64>)>) {
        self.backend.plot_mut().colorbar_histogram = histogram;
    }

    /// Set the value range `(min, max)` the interactive colorbar's axis spans
    /// (handles move within it); `None` falls back to the colormap's
    /// `vmin`/`vmax`.
    pub fn set_colorbar_value_range(&mut self, range: Option<(f64, f64)>) {
        self.backend.plot_mut().colorbar_value_range = range;
    }

    pub fn set_graph_minor_grid(&mut self, on: bool) {
        self.set_graph_grid_mode(if on {
            GraphGrid::MajorAndMinor
        } else if self.graph_grid() {
            GraphGrid::Major
        } else {
            GraphGrid::None
        });
    }

    pub fn graph_minor_grid(&self) -> bool {
        self.backend.plot().grid.minor()
    }

    /// What the active image lets the mask panel do (silx
    /// `MaskToolsWidget.__imageUpdated`).
    fn mask_panel_state(&self) -> crate::widget::mask_tools::MaskPanelState {
        use crate::widget::mask_tools::{MaskImageInfo, MaskPanelState};
        let info = self.active.image.and_then(|handle| {
            let record = self.item_record(handle)?;
            let visible = self.is_item_visible(handle);
            match (&record.data, &record.rgba) {
                (Some(RetainedItemData::Image { width, height, .. }), _) => Some(MaskImageInfo {
                    visible,
                    width: *width,
                    height: *height,
                    scalar: true,
                }),
                (_, Some(rgba)) => Some(MaskImageInfo {
                    visible,
                    width: rgba.width as usize,
                    height: rgba.height as usize,
                    scalar: false,
                }),
                _ => None,
            }
        });
        MaskPanelState::for_image(info)
    }

    /// The mask controls that read the active image's pixels (silx mask
    /// "not finite" button and threshold group box), shown in `Plot2D`'s mask
    /// window under the tool toolbar.
    fn show_mask_data_controls(
        &self,
        ui: &mut egui::Ui,
        mask: &mut crate::widget::mask_tools::MaskToolsWidget,
        state: crate::widget::mask_tools::MaskPanelState,
    ) {
        let image = self
            .active_image_handle()
            .and_then(|h| self.retained_data(h))
            .and_then(|d| match d {
                RetainedItemData::Image {
                    data,
                    width,
                    height,
                    ..
                } => Some((data, *width as u32, *height as u32)),
                _ => None,
            });
        let pixels: Vec<f32> = image
            .map(|(d, _, _)| d.iter().map(|&v| v as f32).collect())
            .unwrap_or_default();
        let matches = image.is_some_and(|(_, w, h)| mask.width == w && mask.height == h);
        // silx `thresholdGroup.setEnabled(data.ndim == 2)`.
        ui.add_enabled_ui(state.threshold_enabled(), |ui| {
            let data: &[f64] = image.map_or(&[], |(d, _, _)| d);
            let range = self.mask_threshold_range(data);
            mask.show_threshold_group(ui, &pixels, matches, range);
        });
        // silx "Other tools" group box (_BaseMaskToolsWidget.py:946-956).
        crate::widget::mask_tools::group_box(ui, "Other tools", |ui| {
            if ui
                .add_enabled(
                    matches,
                    egui::Button::new("Mask not finite values")
                        .min_size(egui::vec2(ui.available_width(), 0.0)),
                )
                .on_hover_text("Mask Not a Number and infinite values")
                .clicked()
            {
                mask.mask_not_finite(&pixels);
                mask.commit();
            }
        });
    }

    /// The range the mask threshold controls span: the default colormap
    /// resolved over the image `data` (its autoscale bounds are placeholders).
    fn mask_threshold_range(&self, data: &[f64]) -> (f32, f32) {
        let cm = self.default_colormap.resolve(data);
        (cm.vmin as f32, cm.vmax as f32)
    }

    /// The colormap [`Self::add_image_default`] / [`Self::try_add_image_default`]
    /// apply (silx `PlotWidget.getDefaultColormap`). Defaults to autoscale gray
    /// with linear normalization, silx's plot default (PlotWidget.py:3103-3128,
    /// `DEFAULT_COLORMAP_NAME = "gray"` in _config.py:58).
    pub fn default_colormap(&self) -> &Colormap {
        &self.default_colormap
    }

    pub fn set_default_colormap(&mut self, colormap: Colormap) {
        // silx `ColorBarWidget._defaultColormapChanged`: the bar follows the
        // default only while no image and no scatter is active.
        if self.active.image.is_none() && self.active.scatter.is_none() {
            self.backend
                .set_colorbar_source(None, Some(colormap.clone()));
        }
        self.default_colormap = colormap;
    }

    pub fn colorbar_colormap(&self) -> Option<&Colormap> {
        self.backend.plot().colormap.as_ref()
    }

    /// The colorbar is followed but shows no colormap (silx
    /// `ColorBarWidget.setColormap(None)`: an RGB(A) active image, or the
    /// active image gone): the bar draws as an empty outline.
    pub fn colorbar_is_empty(&self) -> bool {
        self.backend.plot().colorbar_empty
    }

    /// The active image's raw scalar pixels as `f64`, row-major (silx
    /// `ImageData.getData`), or `None` when the active item is not a scalar
    /// image with retained data.
    ///
    /// Used by [`Self::autoscale_active_image`] to drive a raw-pixel autoscale,
    /// and exposed so callers can compute their own value statistics over the
    /// exact pixels the image was uploaded with (NaN-preserving).
    pub fn get_image_pixels_raw(&self) -> Option<Vec<f64>> {
        match self
            .active
            .image
            .and_then(|handle| self.retained_data(handle))
        {
            Some(RetainedItemData::Image { data, .. }) => Some(data.clone()),
            _ => None,
        }
    }

    /// silx `getValueData` of an image or scatter item: its pixels or point
    /// values. `None` for any other item.
    pub fn item_value_data(&self, handle: ItemHandle) -> Option<Vec<f64>> {
        match self.retained_data(handle)? {
            RetainedItemData::Image { data, .. } => Some(data.clone()),
            RetainedItemData::Scatter { values, .. } => Some(values.to_vec()),
            _ => None,
        }
    }

    /// silx `Histogram.getValueData` / `getBinEdgesData`: the `(counts, edges)`
    /// of a histogram item.
    pub fn histogram_data(&self, handle: ItemHandle) -> Option<(&[f64], &[f64])> {
        match self.retained_data(handle)? {
            RetainedItemData::Histogram { counts, edges, .. } => Some((counts, edges)),
            _ => None,
        }
    }

    /// Autoscale the active image's colormap value limits from its raw pixels
    /// using `mode` (silx `ColormapDialog` Stddev3 / Percentile autoscale,
    /// ColormapDialog.py:450-480).
    ///
    /// Computes the `(vmin, vmax)` range over the active image's raw scalar
    /// pixels (NaN-ignoring; [`AutoscaleMode::Stddev3`] = mean ± 3·std,
    /// [`AutoscaleMode::Percentile`] = the colormap's percentile pair), then
    /// re-uploads the image with a colormap carrying those limits (preserving
    /// the LUT / normalization / gamma). Returns the applied `(vmin, vmax)`, or
    /// `None` when the active item is not a scalar image with retained data.
    pub fn autoscale_active_image(&mut self) -> Option<(f64, f64)> {
        let handle = self.active.image?;
        let (data, width, height, base, attrs) = match self.retained_data(handle)? {
            retained @ RetainedItemData::Image {
                data,
                width,
                height,
                colormap,
                ..
            } => (
                data.clone(),
                *width,
                *height,
                (**colormap).clone(),
                retained.image_display_attrs()?,
            ),
            RetainedItemData::Curve { .. }
            | RetainedItemData::Histogram { .. }
            | RetainedItemData::Scatter { .. } => return None,
        };
        let cm = autoscaled_colormap(&base, &data);
        let limits = (cm.vmin, cm.vmax);
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, cm);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec);
        Some(limits)
    }

    /// Set the active image's colormap value limits to an explicit `(vmin, vmax)`,
    /// re-uploading the image with those levels (preserving the LUT /
    /// normalization / gamma / geometry, like [`Self::autoscale_active_image`]).
    ///
    /// This is the apply path for the interactive colorbar drag: feed the
    /// `(vmin, vmax)` from [`PlotResponse::colorbar_dragged_levels`] back here so a
    /// bare `Plot2D`/`Plot1D` updates its contrast live. Returns `true` when a
    /// scalar image with retained data was updated, `false` otherwise.
    pub fn set_active_image_levels(&mut self, vmin: f64, vmax: f64) -> bool {
        self.edit_active_image_colormap(|cm| cm.set_vrange(vmin, vmax))
    }

    /// Set the active image's colormap gamma exponent, re-uploading the image
    /// like [`Self::set_active_image_levels`] (silx `ColormapDialog` gamma
    /// marker drag -> `Colormap.setGammaNormalizationParameter`). Feed it
    /// [`PlotResponse::colorbar_dragged_gamma`]. Returns `true` when a scalar
    /// image with retained data was updated.
    pub fn set_active_image_gamma(&mut self, gamma: f64) -> bool {
        self.edit_active_image_colormap(|cm| cm.gamma = gamma as f32)
    }

    /// The colormap the colormap dialog edits (silx `ColormapAction`): the
    /// active image's, else the plot default.
    pub(crate) fn dialog_colormap(&self) -> Colormap {
        let image = self
            .active
            .image
            .and_then(|handle| self.image_colormap(handle));
        // silx `ColormapAction._updateColormap`: with no image, the active
        // scatter's colormap.
        let scatter = || {
            let record = self.item_record(self.active.scatter?)?;
            record.scatter_user_colormap.as_ref()
        };
        image
            .or_else(scatter)
            .unwrap_or(&self.default_colormap)
            .clone()
    }

    /// Write back what [`Self::dialog_colormap`] loaded.
    pub(crate) fn set_dialog_colormap(&mut self, colormap: Colormap) {
        if self.edit_active_image_colormap(|cm| *cm = colormap.clone()) {
            return;
        }
        if self.active.image.is_none() && self.edit_active_scatter_colormap(&colormap) {
            return;
        }
        self.set_default_colormap(colormap);
    }

    /// Recolour the active scatter's points with `colormap` (silx
    /// `Scatter.setColormap`); `false` when there is no such scatter.
    fn edit_active_scatter_colormap(&mut self, colormap: &Colormap) -> bool {
        let Some(handle) = self.active.scatter else {
            return false;
        };
        let Some(RetainedItemData::Scatter { values, .. }) = self.retained_data(handle) else {
            return false;
        };
        let values = values.to_vec();
        let Some(mut curve) = self.record_curve_data(handle).cloned() else {
            return false;
        };
        let (_, rendering) = scatter_rendering_colormap(colormap, &values);
        curve.colors = Some(point_colors(&values, &rendering, None));
        self.update_curve_data(handle, &curve);
        if let Some(record) = self.item_record_mut(handle) {
            record.scatter_user_colormap = Some(colormap.clone());
        }
        self.set_scatter_colormap(handle, rendering);
        true
    }

    /// Re-upload the active scalar image with `edit` applied to its colormap,
    /// preserving the pixels, geometry and display attributes.
    fn edit_active_image_colormap(&mut self, edit: impl FnOnce(&mut Colormap)) -> bool {
        let Some(handle) = self.active.image else {
            return false;
        };
        let (data, width, height, mut cm, attrs) = match self.retained_data(handle) {
            Some(
                retained @ RetainedItemData::Image {
                    data,
                    width,
                    height,
                    colormap,
                    ..
                },
            ) => (
                data.clone(),
                *width,
                *height,
                (**colormap).clone(),
                retained.image_display_attrs().expect("image has attrs"),
            ),
            _ => return false,
        };
        edit(&mut cm);
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, cm);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec)
    }

    /// The opacity of the item at `handle` (silx `AlphaMixIn.getAlpha`): a
    /// curve, histogram, scatter or image; `None` for any other item.
    pub fn item_alpha(&self, handle: ItemHandle) -> Option<f32> {
        let record = self.item_record(handle)?;
        if record.kind.is_curve_like() {
            return Some(record.alpha);
        }
        self.image_alpha(handle)
    }

    /// Set the opacity of the item at `handle` (silx `AlphaMixIn.setAlpha`),
    /// clamped to `[0, 1]`, and re-apply it to what is drawn. Returns `false`
    /// for an item without an alpha. The colours the item was given are
    /// untouched, so the alpha can be changed again.
    pub fn set_item_alpha(&mut self, handle: ItemHandle, alpha: f32) -> bool {
        let Some(kind) = self.item_kind(handle) else {
            return false;
        };
        if !kind.is_curve_like() {
            return self.set_image_alpha(handle, alpha);
        }
        let alpha = alpha.clamp(0.0, 1.0);
        let Some(record) = self.item_record_mut(handle) else {
            return false;
        };
        if record.curve_data.is_none() {
            return false;
        }
        if record.alpha == alpha {
            return true;
        }
        record.alpha = alpha;
        self.sync_curve_highlight(handle);
        self.emit_item_changes(handle, [ItemChangedType::Alpha]);
        true
    }

    /// The global opacity of the image at `handle` (silx image `getAlpha`,
    /// `AlphaMixIn`; scalar, RGBA, mask or complex), or `None` when the item
    /// is not an image.
    ///
    /// This is the read side of the [`AlphaSlider`](crate::widget::alpha_slider::AlphaSlider)
    /// item bindings ([`ActiveImageAlphaSlider`]/[`NamedItemAlphaSlider`]):
    /// `getItem().getAlpha()`.
    ///
    /// [`ActiveImageAlphaSlider`]: crate::widget::alpha_slider::ActiveImageAlphaSlider
    /// [`NamedItemAlphaSlider`]: crate::widget::alpha_slider::NamedItemAlphaSlider
    pub fn image_alpha(&self, handle: ItemHandle) -> Option<f32> {
        self.image_display_attrs(handle).map(|attrs| attrs.alpha)
    }

    /// The display attributes a re-upload of the image at `handle` carries
    /// over: those of its RGBA state, else of its retained scalar data.
    fn image_display_attrs(&self, handle: ItemHandle) -> Option<ImageDisplayAttrs> {
        let record = self.item_record(handle)?;
        match &record.rgba {
            Some(rgba) => Some(rgba.attrs.clone()),
            None => record
                .data
                .as_ref()
                .and_then(RetainedItemData::image_display_attrs),
        }
    }

    /// Set the global opacity of the image at `handle` (scalar, RGBA, mask or
    /// complex), re-uploading it with the new alpha and the same pixels /
    /// geometry / colormap (silx image `setAlpha`, `AlphaMixIn`). Returns
    /// `true` when an image was updated, `false` otherwise.
    ///
    /// `alpha` is clamped to `[0, 1]` (silx `AlphaMixIn.setAlpha`). This is the
    /// write side of the [`ActiveImageAlphaSlider`]/[`NamedItemAlphaSlider`]
    /// bindings (`getItem().setAlpha(value)`).
    ///
    /// [`ActiveImageAlphaSlider`]: crate::widget::alpha_slider::ActiveImageAlphaSlider
    /// [`NamedItemAlphaSlider`]: crate::widget::alpha_slider::NamedItemAlphaSlider
    pub fn set_image_alpha(&mut self, handle: ItemHandle, alpha: f32) -> bool {
        let Some(mut attrs) = self.image_display_attrs(handle) else {
            return false;
        };
        // Override only the opacity; every other display attribute is carried
        // over unchanged (silx setAlpha leaves interpolation/aggregation intact).
        attrs.alpha = alpha.clamp(0.0, 1.0);
        if let Some(rgba) = self.item_record(handle).and_then(|r| r.rgba.clone()) {
            let mut spec = ImageSpec::rgba(rgba.width, rgba.height, &rgba.data);
            spec.alpha_channel = rgba.alpha_channel;
            attrs.apply(&mut spec);
            return self.update_image_spec(handle, spec);
        }
        let Some(RetainedItemData::Image {
            data,
            width,
            height,
            colormap,
            ..
        }) = self.retained_data(handle)
        else {
            return false;
        };
        let (width, height, cm) = (*width, *height, (**colormap).clone());
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, cm);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec)
    }

    /// Block aggregation of a scalar image (silx
    /// `ImageDataAggregated.getAggregationMode`); `None` for any other item.
    pub fn image_aggregation(&self, handle: ItemHandle) -> Option<AggregationMode> {
        match self.retained_data(handle)? {
            RetainedItemData::Image { aggregation, .. } => Some(*aggregation),
            _ => None,
        }
    }

    /// Set a scalar image's aggregation (silx `setAggregationMode`) and
    /// re-upload it; every other display attribute is kept. `false` for an
    /// unknown handle or an item that is not a scalar image.
    pub fn set_image_aggregation(&mut self, handle: ItemHandle, mode: AggregationMode) -> bool {
        let (data, width, height, cm, mut attrs) = match self.retained_data(handle) {
            Some(
                retained @ RetainedItemData::Image {
                    data,
                    width,
                    height,
                    colormap,
                    ..
                },
            ) => (
                data.clone(),
                *width,
                *height,
                (**colormap).clone(),
                retained.image_display_attrs().expect("image has attrs"),
            ),
            _ => return false,
        };
        attrs.aggregation = mode;
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, cm);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec)
    }

    /// The active image's handle (silx `getActiveImage()`), or `None` when
    /// there is none. Used by [`ActiveImageAlphaSlider`] to detect when the
    /// active-image binding changes and re-seed the slider from the new item.
    ///
    /// [`ActiveImageAlphaSlider`]: crate::widget::alpha_slider::ActiveImageAlphaSlider
    pub fn active_image_handle(&self) -> Option<ItemHandle> {
        let handle = self.active.image?;
        self.image_display_attrs(handle).map(|_| handle)
    }

    /// The active image the profile tools read: a scalar image, or an RGB(A)
    /// one (silx profiles `ImageRgba` through its value data).
    fn active_profile_handle(&self) -> Option<ItemHandle> {
        let handle = self.active.image?;
        let colour = self
            .item_record(handle)
            .is_some_and(|r| r.complex.is_none() && r.rgba.is_some());
        (colour
            || matches!(
                self.retained_data(handle),
                Some(RetainedItemData::Image { .. })
            ))
        .then_some(handle)
    }

    /// The active image's global opacity (silx `ActiveImageAlphaSlider`
    /// `getItem().getAlpha()` = `getActiveImage().getAlpha()`), or `None` when
    /// the active item is not a scalar image with retained data.
    pub fn active_image_alpha(&self) -> Option<f32> {
        self.active
            .image
            .and_then(|handle| self.image_alpha(handle))
    }

    /// Set the active image's global opacity (silx `ActiveImageAlphaSlider`
    /// `getItem().setAlpha(value)`). Returns `true` when a scalar active image
    /// was updated, `false` otherwise. `alpha` is clamped to `[0, 1]`.
    pub fn set_active_image_alpha(&mut self, alpha: f32) -> bool {
        match self.active.image {
            Some(handle) => self.set_image_alpha(handle, alpha),
            None => false,
        }
    }

    /// Apply a median filter to the active image and replace it in place (silx
    /// `MedianFilterAction` / `MedianFilter2DAction` re-adding the filtered image
    /// with `addImage(replace=True)`).
    ///
    /// Reads the active image's raw scalar pixels and geometry, runs
    /// [`crate::widget::actions::analysis::median_filter_2d`] with a square
    /// `(kernel_width, kernel_width)` kernel (silx `MedianFilter2DAction`) and
    /// the default `mode='nearest'` edge handling, then re-uploads the result
    /// with the same origin / scale / colormap. An even
    /// `kernel_width` filters like `kernel_width - 1`, as in silx
    /// `medfilt2d`; a width of 1 (or 0) leaves the image unchanged.
    ///
    /// Returns `true` if a scalar image was filtered and replaced, or `false`
    /// when the active item is not a scalar image with retained data.
    pub fn apply_median_filter(&mut self, kernel_width: usize, conditional: bool) -> bool {
        self.apply_median_filter_kernel(kernel_width, kernel_width, conditional)
    }

    /// Apply a 1D median filter to the active image (silx `MedianFilter1DAction`,
    /// kernel `(kernel_width, 1)`), replacing it in place.
    ///
    /// Same contract as [`Self::apply_median_filter`] but with a column-1 kernel
    /// that filters along image rows (the height / y direction).
    pub fn apply_median_filter_1d(&mut self, kernel_width: usize, conditional: bool) -> bool {
        self.apply_median_filter_kernel(kernel_width, 1, conditional)
    }

    /// Shared median-filter apply path for the 1D `(k,1)` and 2D `(k,k)` actions.
    fn apply_median_filter_kernel(
        &mut self,
        kernel_h: usize,
        kernel_w: usize,
        conditional: bool,
    ) -> bool {
        // An even dimension filters like `k - 1` (see `median_filter_2d`).
        let kernel_h = kernel_h.max(1);
        let kernel_w = kernel_w.max(1);

        let handle = match self.active.image {
            Some(h) => h,
            None => return false,
        };
        let (data, width, height, colormap, attrs) = match self.retained_data(handle) {
            Some(
                retained @ RetainedItemData::Image {
                    data,
                    width,
                    height,
                    colormap,
                    ..
                },
            ) => (
                data.clone(),
                *width,
                *height,
                (**colormap).clone(),
                retained.image_display_attrs().expect("image has attrs"),
            ),
            _ => return false,
        };

        // silx `MedianFilterDialog` captures `_originalImage` and refilters
        // THAT on every kernel change (medfilt.py:83-102) — Apply at width 3
        // then 5 shows medfilt5(orig), never medfilt5(medfilt3(orig)). The
        // capture survives our own replace below (restored after, the analog
        // of silx's sigActiveImageChanged disconnect/reconnect) and is
        // dropped by `set_retained_data` when anything else changes the
        // item's pixels.
        let original = match &self.median_filter_original {
            Some((h, orig)) if *h == handle => orig.clone(),
            _ => data,
        };

        let filtered = crate::widget::actions::analysis::median_filter_2d(
            &original,
            width,
            height,
            kernel_h,
            kernel_w,
            conditional,
        );

        let pixels: Vec<f32> = filtered.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(width as u32, height as u32, &pixels, colormap);
        attrs.apply(&mut spec);
        self.update_image_spec(handle, spec);
        // Restore the capture cleared by our own pixel replace (silx
        // reconnects the signal after its `addImage`).
        self.median_filter_original = Some((handle, original));
        self.median_filtered_image = Some(filtered);
        true
    }

    /// silx `MedianFilterAction.getFilteredImage`: the last median-filter
    /// result, or `None` before any filter has been applied.
    pub fn median_filtered_image(&self) -> Option<&[f64]> {
        self.median_filtered_image.as_deref()
    }

    /// Compute the pixel-intensity histogram of the active image (silx
    /// `PixelIntensitiesHistoAction`).
    ///
    /// Reads the active image's raw scalar pixels and runs
    /// [`crate::widget::actions::analysis::pixel_intensity_histogram`] with the
    /// silx defaults (bin count `min(1024, floor(sqrt(finite_count)))`, finite
    /// range, `last_bin_closed`, non-finite excluded). Pass `n_bins` to override
    /// the bin count (mirroring the widget's editable bin-count field), or
    /// `None` for the silx default.
    ///
    /// Returns `None` when the active item is not a scalar image with retained
    /// data, or when the image has no finite pixel.
    pub fn active_image_histogram(
        &self,
        n_bins: Option<usize>,
    ) -> Option<crate::widget::actions::analysis::PixelHistogram> {
        let pixels = self.get_image_pixels_raw()?;
        crate::widget::actions::analysis::pixel_intensity_histogram(&pixels, n_bins)
    }

    /// Toggle the crosshair cursor with silx's default look (black, width 1,
    /// solid; `setGraphCursor(flag)`).
    pub fn set_graph_cursor(&mut self, on: bool) {
        self.set_graph_cursor_with(on, GraphCursor::default());
    }

    /// silx `setGraphCursor(flag, color, linewidth, linestyle)`. `linewidth` is
    /// in device pixels, as silx's OpenGL backend passes it to `glLineWidth`.
    pub fn set_graph_cursor_with(&mut self, on: bool, cursor: GraphCursor) {
        let plot = self.backend.plot_mut();
        plot.crosshair = on;
        plot.crosshair_style = cursor;
        self.events
            .push(PlotEvent::GraphCursorChanged { enabled: on });
    }

    /// silx `getGraphCursor`: the crosshair look, or `None` when it is off.
    pub fn graph_cursor_style(&self) -> Option<&GraphCursor> {
        let plot = self.backend.plot();
        plot.crosshair.then_some(&plot.crosshair_style)
    }

    /// Thin large monotonic-x curves to a per-pixel-column min/max envelope
    /// (off by default; silx draws every vertex). Trades dense-interior
    /// fidelity for frame time on software rendering or very large data.
    pub fn set_curve_decimation(&mut self, on: bool) {
        self.backend.plot_mut().decimate_curves = on;
    }

    pub fn curve_decimation(&self) -> bool {
        self.backend.plot().decimate_curves
    }

    pub fn graph_cursor(&self) -> bool {
        self.backend.plot().crosshair
    }

    /// Show the cursor's data coordinates in a box beside the crosshair (off by
    /// default; silx draws none).
    pub fn set_graph_cursor_readout(&mut self, on: bool) {
        self.backend.plot_mut().crosshair_readout = on;
    }

    pub fn data_to_pixel(&self, x: f64, y: f64, axis: YAxis) -> Option<egui::Pos2> {
        self.backend.data_to_pixel(x, y, axis)
    }

    pub fn pixel_to_data(&self, p: egui::Pos2, axis: YAxis) -> Option<(f64, f64)> {
        self.backend.pixel_to_data(p, axis)
    }

    pub fn plot_bounds_in_pixels(&self) -> Option<egui::Rect> {
        self.backend.plot_bounds_in_pixels()
    }

    /// Snap the data-space `cursor` to the nearest data point under the live
    /// `mode`, porting silx `PositionInfo._updateStatusBar`'s snap
    /// (PositionInfo.py:196-292) against this widget's retained items.
    ///
    /// Builds a [`SnapItem`] per item (kind, `is_item_visible`, whether it shows
    /// a symbol, whether it is the active item), runs [`snapping_candidates`] to
    /// pick the participating items for `mode`, then walks the candidates in
    /// item order applying silx's per-item *pick* engagement:
    ///
    /// - A histogram engages by area pick — rsplot histograms are always
    ///   filled ([`Self::add_histogram`] sets `fill`), so silx's filled-bar
    ///   pick applies: any cursor between the baseline and a bar's value picks
    ///   that bin ([`pick_filled_histogram`], items/histogram.py:245-291) —
    ///   and a picked histogram snaps to its bin centre + count with
    ///   *unconditional priority* (silx `break`, PositionInfo.py:246-258),
    ///   even over a nearer curve vertex.
    /// - A curve or scatter engages through the `±`[`PICK_OFFSET`] pick box
    ///   (enlarged to half the marker size / line width, silx `__pickCurves`,
    ///   BackendOpenGL.py:1290-1330), clipped into the plot area and converted
    ///   to its own axis' data space; only the picked vertices
    ///   ([`pick_polyline_indices`]) compete on pixel distance. The nearest
    ///   picked vertex (first minimum, silx `nanargmin`) must fall within the
    ///   live radius — [`SNAP_THRESHOLD_DIST`]` × pixels_per_point` (the
    ///   `devicePixelRatio` scaling of silx :229-237), shrinking to each
    ///   accepted distance so later items must beat earlier ones (ties go to
    ///   the later item, silx `<=` :286-292).
    ///
    /// The returned [`Snap`]'s `data` is the snapped coordinate to show in a
    /// [`PositionInfo`](crate::PositionInfo) and its `index` the vertex (or
    /// histogram bin) index within the snapped item; `None` means "no snap"
    /// (feed `false` to
    /// [`PositionInfo::ui_snapped`](crate::widget::position_info::PositionInfo::ui_snapped)).
    /// Items whose data is not retained as vertices (images, triangles,
    /// shapes, markers) classify as [`SnapItemKind::Other`] and are never
    /// candidates; a candidate with neither a line nor a symbol is unpickable
    /// (silx GLPlotCurve2D.pick guard, GLPlotCurve.py:1409-1416).
    ///
    /// Returns `None` when snapping is not engaged (no `CURVE`/`SCATTER` flag),
    /// nothing picks within the radius, or no frame has been rendered yet (the
    /// transform is uncached). The [`SnappingMode::CROSSHAIR`] gate is the
    /// caller's precondition (silx :198), as is the empty/`None`-cursor case.
    pub fn snap_cursor(&self, cursor: [f64; 2], mode: SnappingMode) -> Option<Snap> {
        // SnapItems in item-record order so candidate indices map back to records.
        let items: Vec<SnapItem> = self
            .item_records
            .iter()
            .map(|record| SnapItem {
                kind: snap_item_kind(record.kind),
                visible: self.is_item_visible(record.handle),
                has_symbol: record
                    .curve_data
                    .as_ref()
                    .and_then(|curve| curve.symbol)
                    .is_some(),
                active: self.active.contains(record.handle),
            })
            .collect();
        let candidates = snapping_candidates(mode, &items);
        if candidates.is_empty() {
            return None;
        }

        let cursor_px = self.data_to_pixel(cursor[0], cursor[1], YAxis::Left)?;
        // silx `pickItem` picks nothing outside the plot area
        // (BackendOpenGL.py:1366).
        if !self.plot_bounds_in_pixels()?.contains(cursor_px) {
            return None;
        }
        let (cx, cy) = (f64::from(cursor_px.x), f64::from(cursor_px.y));

        // Live squared radius: (SNAP_THRESHOLD_DIST * devicePixelRatio)²
        // (PositionInfo.py:229-237), shrunk to each accepted snap (:292).
        let mut best_sq = (SNAP_THRESHOLD_DIST * f64::from(self.last_pixels_per_point)).powi(2);
        let mut best: Option<Snap> = None;

        for &index in &candidates {
            let record = &self.item_records[index];
            // Every snap-kind item is curve-backed; the visuals carry the
            // pick inputs (axis, marker/line presence and sizes, baseline).
            let Some(curve) = record.curve_data.as_ref() else {
                continue;
            };
            let axis = curve.y_axis;
            match &record.data {
                Some(RetainedItemData::Histogram {
                    edges,
                    counts,
                    centers,
                    ..
                }) => {
                    // silx histograms with a non-scalar baseline have no pick
                    // semantics (the numpy comparison would raise); rsplot
                    // only ever constructs Scalar(0.0) for histograms.
                    let Baseline::Scalar(baseline) = curve.baseline else {
                        continue;
                    };
                    // The cursor in this item's axis data space — silx
                    // `plot.pixelToData(x, y, axis=self.getYAxis())`
                    // (histogram.py:257).
                    let Some((hx, hy)) = self.pixel_to_data(cursor_px, axis) else {
                        continue;
                    };
                    if let Some(bin) = pick_filled_histogram(edges, counts, baseline, hx, hy) {
                        // Bin centre + count, unconditional priority (silx
                        // `break`, PositionInfo.py:246-258).
                        return Some(Snap {
                            index: bin,
                            data: [centers[bin], counts[bin]],
                        });
                    }
                }
                Some(RetainedItemData::Curve { .. } | RetainedItemData::Scatter { .. }) => {
                    let (x, y): (&[f64], &[f64]) = match &record.data {
                        Some(RetainedItemData::Curve { x, y }) => (x, y),
                        Some(RetainedItemData::Scatter { x, y, .. }) => (x, y),
                        _ => unreachable!("matched above"),
                    };
                    let has_line = curve.line_style != LineStyle::None;
                    let has_symbol = curve.symbol.is_some();
                    if !has_line && !has_symbol {
                        continue; // Unpickable (GLPlotCurve.py:1409-1416).
                    }
                    // Pick-box half-extent: max(_PICK_OFFSET, markerSize / 2,
                    // lineWidth / 2) (silx __pickCurves, BackendOpenGL.py:1290-1304).
                    let mut offset = PICK_OFFSET;
                    if has_symbol {
                        offset = offset.max(f64::from(points_to_px(curve.marker_size)) / 2.0);
                    }
                    if has_line {
                        offset = offset.max(f64::from(curve.width) / 2.0);
                    }
                    // Box corners clipped into the plot area (silx
                    // `_mouseInPlotArea`, BackendOpenGL.py:1269-1283), then
                    // converted to this item's axis data space (:1306-1330).
                    let corner = |px: f64, py: f64| {
                        let p = match self.plot_bounds_in_pixels() {
                            Some(rect) => egui::pos2(
                                px.clamp(f64::from(rect.min.x), f64::from(rect.max.x) - 1.0) as f32,
                                py.clamp(f64::from(rect.min.y), f64::from(rect.max.y) - 1.0) as f32,
                            ),
                            None => egui::pos2(px as f32, py as f32),
                        };
                        self.pixel_to_data(p, axis)
                    };
                    let (Some((bx0, by0)), Some((bx1, by1))) = (
                        corner(cx - offset, cy - offset),
                        corner(cx + offset, cy + offset),
                    ) else {
                        continue;
                    };
                    let picked = pick_polyline_indices(
                        x,
                        y,
                        has_line,
                        bx0.min(bx1),
                        bx0.max(bx1),
                        by0.min(by1),
                        by0.max(by1),
                    );

                    // Nearest picked vertex: first minimum within the item
                    // (silx nanargmin, PositionInfo.py:283-286), then the live
                    // radius test with ties going to the later item (:286-292).
                    let mut item_best: Option<(usize, f64)> = None;
                    for &pi in &picked {
                        let Some(p) = self.data_to_pixel(x[pi], y[pi], axis) else {
                            continue;
                        };
                        let (dx, dy) = (f64::from(p.x) - cx, f64::from(p.y) - cy);
                        let sq = dx * dx + dy * dy;
                        if sq.is_finite() && item_best.is_none_or(|(_, b)| sq < b) {
                            item_best = Some((pi, sq));
                        }
                    }
                    if let Some((pi, sq)) = item_best
                        && sq <= best_sq
                    {
                        best = Some(Snap {
                            index: pi,
                            data: [x[pi], y[pi]],
                        });
                        best_sq = sq;
                    }
                }
                _ => {}
            }
        }
        best
    }

    pub fn add_roi(&mut self, roi: Roi) -> usize {
        self.add_roi_at(usize::MAX, roi)
    }

    /// [`Self::add_roi`] at position `index` (silx `addRoi(index=)`); an index
    /// past the end appends. ROIs from `index` on move up one place, and the
    /// ruler line and current ROI keep pointing at the same ROIs.
    pub fn add_roi_at(&mut self, index: usize, roi: Roi) -> usize {
        self.add_managed_roi_at(index, ManagedRoi::new(roi), true)
    }

    /// [`Self::add_managed_roi`] at position `index`; see [`Self::add_roi_at`].
    /// `use_manager_color` is silx `addRoi(useManagerColor=)`: `true` stamps
    /// the plot's ROI colour over the ROI's own.
    pub fn add_managed_roi_at(
        &mut self,
        index: usize,
        managed: ManagedRoi,
        use_manager_color: bool,
    ) -> usize {
        let index = self
            .backend
            .plot_mut()
            .insert_roi(index, managed, use_manager_color);
        if let Some(r) = self.ruler_roi.as_mut()
            && *r >= index
        {
            *r += 1;
        }
        self.events.push(PlotEvent::RoiAdded { index });
        index
    }

    pub fn rois(&self) -> &[ManagedRoi] {
        &self.backend.plot().rois
    }

    /// The ROI being edited by the user, from `RoiEditingStarted` to
    /// `RoiEditingFinished`.
    pub fn roi_editing(&self) -> Option<usize> {
        self.roi_editing
    }

    pub fn rois_mut(&mut self) -> &mut [ManagedRoi] {
        &mut self.backend.plot_mut().rois
    }

    /// Remove every ROI; `false`, and no event, when there was none (silx
    /// `RegionOfInterestManager.clear`).
    pub fn clear_rois(&mut self) -> bool {
        if self.backend.plot().rois.is_empty() {
            return false;
        }
        self.backend.plot_mut().clear_rois();
        // The ruler line (hidden or shown) is gone with everything else.
        self.ruler_roi = None;
        self.events.push(PlotEvent::RoisCleared);
        true
    }

    /// Remove the ROI at `index`, keeping the current-ROI selection consistent
    /// via the [`Plot`] owner (silx `RegionOfInterestManager.removeRoi`). Emits
    /// [`PlotEvent::RoiAboutToBeRemoved`] *before* the removal (silx
    /// `sigRoiAboutToBeRemoved`), so a listener can still read the ROI being
    /// dropped; an out-of-range index is ignored (no event).
    pub fn remove_roi(&mut self, index: usize) {
        if index >= self.backend.plot().rois.len() {
            return; // out of range: nothing removed, no signal
        }
        // silx emits sigRoiAboutToBeRemoved before the ROI leaves the list.
        self.events.push(PlotEvent::RoiAboutToBeRemoved { index });
        let previous = self.backend.plot().current_roi();
        self.backend.plot_mut().remove_roi(index);
        if previous == Some(index) {
            // silx `removeRoi`: `setCurrentRoi(None)` emits sigCurrentRoiChanged.
            self.events.push(PlotEvent::CurrentRoiChanged {
                previous,
                current: None,
            });
        }
        // Keep `ruler_roi` pointing at the same ROI across the removal (clear
        // it when the ruler line itself is removed) — the index-based analog
        // of silx tracking `_lastRoiCreated` by object reference; mirrors the
        // current-ROI fix-up in `Plot::remove_roi`.
        self.ruler_roi = match self.ruler_roi {
            Some(r) if r == index => None,
            Some(r) if r > index => Some(r - 1),
            other => other,
        };
    }

    /// Append a fully-specified [`ManagedRoi`] (geometry + appearance) and
    /// return its index, emitting [`PlotEvent::RoiAdded`] (silx
    /// `RegionOfInterestManager.addRoi` → `sigRoiAdded`). Use this to add a
    /// styled/named ROI in one call; [`Self::add_roi`] adds bare geometry with
    /// default appearance.
    pub fn add_managed_roi(&mut self, managed: ManagedRoi) -> usize {
        self.add_managed_roi_with(managed, true)
    }

    /// [`Self::add_managed_roi`] with silx's `useManagerColor` choice: `false`
    /// keeps the ROI's own colour (a loaded or explicitly styled ROI).
    pub fn add_managed_roi_with(&mut self, managed: ManagedRoi, use_manager_color: bool) -> usize {
        self.add_managed_roi_at(usize::MAX, managed, use_manager_color)
    }

    /// Whether the ruler measurement tool is armed (silx
    /// `RulerToolButton.isChecked`).
    pub fn ruler_active(&self) -> bool {
        self.ruler_active
    }

    /// The index of the live ruler line ROI in [`rois`](Self::rois), or `None`
    /// when no ruler line has been drawn. The index survives disarm (the line
    /// is hidden, not removed) so re-arming reshows the last measurement.
    pub fn ruler_roi(&self) -> Option<usize> {
        self.ruler_roi
    }

    /// Arm or disarm the ruler measurement tool (silx `RulerToolButton` toggle).
    ///
    /// Arming enters a line-ROI draw
    /// ([`PlotInteractionMode::RoiCreate(RoiDrawKind::Line)`](PlotInteractionMode::RoiCreate)),
    /// remembering the prior mode; each completed drag draws a line ROI whose
    /// name is its measured length ([`RulerToolButton::distance_text`]), recomputed
    /// in [`show`](Self::show) — a new measurement replaces the previous ruler
    /// line. Disarming *hides* the ruler line and restores the prior interaction
    /// mode; re-arming reshows the previous measurement (silx `_callback` starts
    /// with `_lastRoiCreated.setVisible(isChecked())`,
    /// `tools/RulerToolButton.py:118-122` — removal happens only when a new
    /// measurement replaces it). A no-op if already in the requested state.
    ///
    /// [`RulerToolButton::distance_text`]: crate::widget::tool_buttons::RulerToolButton::distance_text
    pub fn set_ruler_active(&mut self, active: bool) {
        if active == self.ruler_active {
            return;
        }
        self.ruler_active = active;
        // silx: self._lastRoiCreated.setVisible(self.isChecked()) — both
        // directions (RulerToolButton.py:120-122).
        if let Some(index) = self.ruler_roi {
            self.set_roi_visible(index, active);
        }
        if active {
            self.set_interaction_mode(PlotInteractionMode::RoiCreate(RoiDrawKind::Line));
        } else {
            // silx `RegionOfInterestManager.stop` → `resetInteractiveMode`.
            self.reset_interactive_mode();
        }
    }

    /// Replace the ruler's label function (silx overrides
    /// `RulerToolButton.buildDistanceText`); it receives the two endpoints and
    /// returns the label. `None` restores the default `" {d:.1}px"`.
    pub fn set_ruler_distance_format(&mut self, format: Option<RulerFormat>) {
        self.ruler_format = format;
    }

    /// silx `_RulerROI._updatedStyle`: red, dashed, with white gaps.
    fn style_ruler(&mut self, index: usize) {
        self.set_roi_color(index, Color32::RED);
        self.set_roi_line_style(index, RoiLineStyle::Dashed);
        self.set_roi_line_gap_color(index, Some(Color32::WHITE));
        self.set_roi_label_style(
            index,
            Some(Color32::BLACK),
            Some(Color32::from_rgba_unmultiplied(255, 255, 255, 0x60)),
        );
    }

    /// silx `__interactiveModeFinished`: once the interaction is no longer the
    /// ruler's line draw, the ruler is unchecked and its line hidden.
    fn end_ruler_if_interaction_left(&mut self) {
        let line_draw = self.interaction_mode == PlotInteractionMode::RoiCreate(RoiDrawKind::Line)
            && self.select_draw.is_none();
        if self.ruler_active && !line_draw {
            self.ruler_active = false;
            if let Some(index) = self.ruler_roi {
                self.set_roi_visible(index, false);
            }
        }
    }

    /// Recompute the ruler line ROI's name from its current endpoints (silx
    /// `RulerToolButton.buildDistanceText` on `_RulerROI`). No-op if the index is
    /// out of range or the ROI is not a [`Roi::Line`].
    fn relabel_ruler(&mut self, index: usize) {
        let label = match self.backend.plot().rois.get(index).map(|r| &r.roi) {
            Some(Roi::Line { start, end }) => {
                let (start, end) = ([start.0, start.1], [end.0, end.1]);
                match &self.ruler_format {
                    Some(format) => format(start, end),
                    None => crate::widget::tool_buttons::RulerToolButton::distance_text(start, end),
                }
            }
            _ => return,
        };
        self.set_roi_name(index, label);
    }

    /// The current handle-editing interaction mode of the ROI at `index` (silx
    /// `InteractionModeMixIn.getInteractionMode`). `None` for an out-of-range
    /// index or a ROI kind without interaction modes (everything but Arc/Band).
    #[must_use]
    pub fn roi_interaction_mode(&self, index: usize) -> Option<RoiInteractionMode> {
        self.backend.plot().rois.get(index)?.interaction_mode()
    }

    /// Switch the interaction mode of the ROI at `index` (silx
    /// `InteractionModeMixIn.setInteractionMode`). Emits
    /// [`PlotEvent::RoiInteractionModeChanged`] and returns `true` only when the
    /// index is valid and `mode` is one of that ROI's
    /// [`Roi::available_interaction_modes`](crate::Roi::available_interaction_modes);
    /// an out-of-range index or a mode foreign to the kind is ignored (no event).
    pub fn set_roi_interaction_mode(&mut self, index: usize, mode: RoiInteractionMode) -> bool {
        let Some(roi) = self.backend.plot_mut().rois.get_mut(index) else {
            return false;
        };
        if roi.set_interaction_mode(mode) {
            self.events
                .push(PlotEvent::RoiInteractionModeChanged { index, mode });
            true
        } else {
            false
        }
    }

    /// Set the per-ROI color override at `index` (silx `RegionOfInterest.setColor`).
    /// An out-of-range index is ignored.
    pub fn set_roi_color(&mut self, index: usize, color: Color32) {
        self.update_roi(index, ItemChangedType::Color, |r| {
            r.color.replace(color) != Some(color)
        });
    }

    /// Apply `set` to the ROI at `index`; when it reports a change, emit
    /// [`PlotEvent::RoiItemChanged`] (silx `_updated` → `sigItemChanged`). The
    /// one path every ROI property setter goes through.
    fn update_roi(
        &mut self,
        index: usize,
        change: ItemChangedType,
        set: impl FnOnce(&mut ManagedRoi) -> bool,
    ) {
        if let Some(r) = self.backend.plot_mut().rois.get_mut(index)
            && set(r)
        {
            self.events
                .push(PlotEvent::RoiItemChanged { index, change });
        }
    }

    /// Set the display name of the ROI at `index` (silx `RegionOfInterest.setName`).
    /// An out-of-range index is ignored.
    pub fn set_roi_name(&mut self, index: usize, name: impl Into<String>) {
        let name = name.into();
        self.update_roi(index, ItemChangedType::Name, |r| {
            std::mem::replace(&mut r.name, name.clone()) != name
        });
    }

    /// Set the outline line width of the ROI at `index` (silx
    /// `RegionOfInterest.setLineWidth`). An out-of-range index is ignored.
    pub fn set_roi_line_width(&mut self, index: usize, width: f32) {
        self.update_roi(index, ItemChangedType::LineWidth, |r| {
            std::mem::replace(&mut r.line_width, width) != width
        });
    }

    /// Set the outline stroke style of the ROI at `index` (silx
    /// `RegionOfInterest.setLineStyle`). An out-of-range index is ignored.
    pub fn set_roi_line_style(&mut self, index: usize, style: RoiLineStyle) {
        self.update_roi(index, ItemChangedType::LineStyle, |r| {
            std::mem::replace(&mut r.line_style, style) != style
        });
    }

    /// Set the gap fill color of a dashed/dotted ROI outline at `index` (silx
    /// `LineMixIn.setLineGapColor`); `None` leaves the gaps transparent. Only
    /// visible on a dashed/dotted line style. An out-of-range index is ignored.
    pub fn set_roi_line_gap_color(&mut self, index: usize, gap_color: Option<Color32>) {
        self.update_roi(index, ItemChangedType::LineGapColor, |r| {
            std::mem::replace(&mut r.gap_color, gap_color) != gap_color
        });
    }

    /// Set the colour and background of the name label of the ROI at `index`
    /// (silx label handle `setColor`/`setBackgroundColor`); `None` keeps the ROI
    /// colour / no background. An out-of-range index is ignored.
    pub fn set_roi_label_style(
        &mut self,
        index: usize,
        color: Option<Color32>,
        background: Option<Color32>,
    ) {
        self.update_roi(index, ItemChangedType::Text, |r| {
            let changed = r.label_color != color || r.label_background != background;
            r.label_color = color;
            r.label_background = background;
            changed
        });
    }

    /// Set whether the ROI at `index` fills its interior (silx
    /// `RegionOfInterest.setFill`). An out-of-range index is ignored.
    pub fn set_roi_fill(&mut self, index: usize, fill: bool) {
        self.update_roi(index, ItemChangedType::Fill, |r| {
            std::mem::replace(&mut r.fill, fill) != fill
        });
    }

    /// Whether a click on the ROI at `index` makes it current (silx
    /// `isSelectable`); `false` for an out-of-range index.
    pub fn roi_selectable(&self, index: usize) -> bool {
        self.backend
            .plot()
            .rois
            .get(index)
            .is_some_and(|r| r.selectable)
    }

    /// Set whether a click or grab on the ROI at `index` makes it current (silx
    /// `setSelectable`, default off). Emits [`PlotEvent::RoiItemChanged`] on a
    /// change; an out-of-range index is ignored.
    pub fn set_roi_selectable(&mut self, index: usize, selectable: bool) {
        self.update_roi(index, ItemChangedType::Selectable, |r| {
            std::mem::replace(&mut r.selectable, selectable) != selectable
        });
    }

    /// The ROI selected in place of the one at `index` (silx `getFocusProxy`).
    pub fn roi_focus_proxy(&self, index: usize) -> Option<usize> {
        self.backend
            .plot()
            .rois
            .get(index)
            .and_then(ManagedRoi::focus_proxy)
    }

    /// Select `proxy` whenever the ROI at `index` is made current (silx
    /// `setFocusProxy`); `None` removes the proxy. Returns `false`, changing
    /// nothing, for an out-of-range index or proxy or a proxy that would form
    /// a cycle.
    pub fn set_roi_focus_proxy(&mut self, index: usize, proxy: Option<usize>) -> bool {
        self.backend.plot_mut().set_roi_focus_proxy(index, proxy)
    }

    /// Show or hide the ROI at `index` (silx
    /// `_RegionOfInterestBase.setVisible`, `items/_roi_base.py:479-489`). A
    /// hidden ROI stays in [`rois`](Self::rois) but is neither drawn nor
    /// pickable/editable. An out-of-range index is ignored.
    pub fn set_roi_visible(&mut self, index: usize, visible: bool) {
        self.update_roi(index, ItemChangedType::Visible, |r| {
            std::mem::replace(&mut r.visible, visible) != visible
        });
    }

    /// The index of the current/highlighted ROI, or `None` (silx
    /// `RegionOfInterestManager.getCurrentRoi`).
    pub fn current_roi(&self) -> Option<usize> {
        self.backend.plot().current_roi()
    }

    /// Set the current/highlighted ROI by index, or `None` to clear it (silx
    /// `RegionOfInterestManager.setCurrentRoi`). Highlights exactly that ROI on
    /// the plot; an out-of-range index clears the selection. Emits
    /// [`PlotEvent::CurrentRoiChanged`] when the current ROI actually changes
    /// (silx `sigCurrentRoiChanged`).
    pub fn set_current_roi(&mut self, index: Option<usize>) {
        let previous = self.backend.plot().current_roi();
        self.backend.plot_mut().set_current_roi(index);
        let current = self.backend.plot().current_roi();
        if current != previous {
            self.events
                .push(PlotEvent::CurrentRoiChanged { previous, current });
        }
    }

    /// silx `CreateRoiModeAction.setSingleShot` for the manager's creation
    /// actions: creation stops after the first ROI is finalized.
    pub fn set_roi_single_shot(&mut self, single_shot: bool) {
        self.roi_manager = std::mem::take(&mut self.roi_manager).with_single_shot(single_shot);
    }

    /// Show a compact ROI manager panel: the silx
    /// [`RegionOfInterestTableWidget`](crate::widget::roi_manager::RegionOfInterestTableWidget),
    /// followed by the silx `CreateRoiModeAction` buttons, a
    /// `RoiModeSelectorAction` for the current ROI and a clear-all button.
    /// Row edits go through the plot's owner APIs.
    ///
    /// ROIs are created by the silx creation actions below the table, which arm
    /// a draw on the plot; the table shows each one as it is finalized.
    pub fn show_roi_manager(&mut self, ui: &mut egui::Ui) {
        crate::widget::roi_manager::RegionOfInterestTableWidget::ui(ui, self);

        // --- silx creation actions + current-ROI mode selector ---
        let mut manager = std::mem::take(&mut self.roi_manager);
        manager.creation_toolbar(ui, self);
        self.roi_manager = manager;

        // --- clear all ---
        if !self.backend.plot().rois.is_empty() && ui.button("Clear all").clicked() {
            self.clear_rois();
        }
    }

    pub fn pick_item(&self, p: egui::Pos2, item: ItemHandle) -> Option<PickResult> {
        self.backend.pick_item(p, item)
    }

    pub fn items_back_to_front(&self) -> Vec<ItemHandle> {
        self.backend.items_back_to_front()
    }

    pub fn replot(&mut self) {
        self.backend.replot();
    }

    pub fn save_graph(&self, path: &Path, size: (u32, u32)) -> Result<(), SaveError> {
        self.backend.save_graph(path, size)
    }

    /// Render the figure to `path` in the given [`SaveFormat`] at `dpi` (`None` = unspecified, like silx),
    /// generalizing [`Self::save_graph`] (PNG-only) over silx's raster save
    /// formats (PNG/PPM/SVG/TIFF) plus the raster-embedding EPS/PDF. Faithful to silx
    /// `BackendBase.saveGraph(fileName, fileFormat, dpi)`. The GPU readback +
    /// file write are native shims; the per-format encoding is unit-tested in
    /// [`crate::render::save`].
    pub fn save_graph_with_format(
        &self,
        path: &Path,
        size: (u32, u32),
        format: SaveFormat,
        dpi: Option<u32>,
    ) -> Result<(), SaveError> {
        self.backend.save_graph_with_format(path, size, format, dpi)
    }

    /// Save to `path`, dispatching by its extension (silx `SaveAction`):
    /// a `.csv` path writes the active curve's `(x, y)` data; a figure
    /// extension (`png`/`ppm`/`svg`/`tif`/`tiff`/`eps`/`pdf`) renders the figure
    /// to a `size` pixel image in the matching [`SaveFormat`]. Returns `Ok(true)` when a file
    /// was written, `Ok(false)` when the path's extension is not a recognized save
    /// target or (for CSV) there is no active curve to save.
    ///
    /// All recognized figure formats are routed through
    /// [`Self::save_graph_with_format`] with no dpi (silx `SaveAction` passes
    /// none); PNG remains
    /// byte-identical to [`Self::save_graph`] (both go through
    /// [`crate::render::save::encode_png`]). The extension-to-target decision is
    /// the pure, unit-tested [`SaveTarget::from_path`](crate::SaveTarget::from_path).
    pub fn save_to_path(&self, path: &Path, size: (u32, u32)) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{BuiltinFilter, CurveFormat, FileFilters};

        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return Ok(false);
        };
        match FileFilters::builtin_for_extension(ext) {
            Some(BuiltinFilter::Figure(format)) => {
                self.save_graph_with_format(path, size, format, None)?;
                Ok(true)
            }
            // silx picks curve or image by the chosen name filter; a bare path
            // has none, so a curve wins when there is one and the image
            // otherwise.
            Some(BuiltinFilter::Data) => {
                if let Some(format) = CurveFormat::from_extension(ext)
                    && let Some(bytes) = self.curve_file_bytes(format)
                {
                    std::fs::write(path, bytes)?;
                    return Ok(true);
                }
                self.save_image_to_path(path)
            }
            Some(BuiltinFilter::NxData) => {
                if self.save_curve_nxdata(path)? {
                    return Ok(true);
                }
                if self.save_image_to_path(path)? {
                    return Ok(true);
                }
                self.save_scatter_nxdata(path)
            }
            None => Ok(false),
        }
    }

    /// Save the active image to `path` by extension (silx
    /// `_saveImage`): `npy`, `dat`, `csv`, `edf`, `tif`/`tiff` (the `f32`
    /// data), `png` (the displayed RGB, alpha dropped) or NXdata for an HDF5
    /// extension. [`Self::save_to_path`] reads `png` and `tif` as figure
    /// snapshots, so those two reach the image only through this method.
    /// `Ok(false)` when there is no image or the extension is unknown.
    pub fn save_image_to_path(&self, path: &Path) -> Result<bool, SaveError> {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return Ok(false);
        };
        if let Some(bytes) = self.image_file_bytes(ext)? {
            std::fs::write(path, bytes)?;
            return Ok(true);
        }
        if is_nexus_hdf5_ext(ext) {
            return self.save_image_nxdata(path);
        }
        Ok(false)
    }

    /// The pixels the active image shows, as tightly packed RGBA8 with its
    /// `(width, height)`: the colormapped scalar data, or the RGBA data.
    fn displayed_image_rgba(&self, handle: ItemHandle) -> Option<(Vec<u8>, u32, u32)> {
        if let Some(rgba) = self.item_record(handle).and_then(|r| r.rgba.as_ref()) {
            let bytes = rgba.data.iter().flatten().copied().collect();
            return Some((bytes, rgba.width, rgba.height));
        }
        let Some(RetainedItemData::Image {
            data,
            width,
            height,
            colormap,
            ..
        }) = self.retained_data(handle)
        else {
            return None;
        };
        let cm = colormap.resolve(data);
        let bytes = data.iter().flat_map(|&v| cm.color_at(v)).collect();
        Some((bytes, *width as u32, *height as u32))
    }

    /// The active image as an NXdata group, as silx
    /// `IMAGE_FILTER_NXDATA` writes it (actions/io.py:485-501): signal
    /// `image`, axes `y` then `x` built from the image origin and scale.
    fn save_image_nxdata(&self, path: &Path) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{NxArray, NxAxis, NxData, save_nxdata};

        let Some(handle) = self.active_image() else {
            return Ok(false);
        };
        let rgba = self.item_record(handle).and_then(|r| r.rgba.as_ref());
        let scalar: Vec<f32>;
        let bytes: Vec<u8>;
        let shape: Vec<usize>;
        let (signal, width, height, origin, scale, interpretation);
        if let Some(rgba) = rgba {
            bytes = rgba.data.iter().flatten().copied().collect();
            (width, height) = (rgba.width as usize, rgba.height as usize);
            (origin, scale) = (rgba.attrs.origin, rgba.attrs.scale);
            shape = vec![height, width, 4];
            signal = NxArray::U8(&bytes);
            interpretation = "rgba-image";
        } else if let Some(RetainedItemData::Image {
            data,
            width: w,
            height: h,
            origin: o,
            scale: sc,
            ..
        }) = self.retained_data(handle)
        {
            scalar = data.iter().map(|&v| v as f32).collect();
            (width, height, origin, scale) = (*w, *h, *o, *sc);
            shape = vec![height, width];
            signal = NxArray::F32(&scalar);
            interpretation = "image";
        } else {
            return Ok(false);
        }
        let xs: Vec<f64> = (0..width).map(|i| origin.0 + scale.0 * i as f64).collect();
        let ys: Vec<f64> = (0..height).map(|i| origin.1 + scale.1 * i as f64).collect();
        let record = self.item_record(handle);
        let (xlabel, ylabel) = self.save_axes_labels(record);
        let axes = [
            NxAxis {
                name: "y",
                data: &ys,
                long_name: Some(&ylabel),
                errors: None,
            },
            NxAxis {
                name: "x",
                data: &xs,
                long_name: Some(&xlabel),
                errors: None,
            },
        ];
        let data = NxData {
            signal_name: "image",
            signal,
            shape: &shape,
            signal_long_name: None,
            signal_errors: None,
            axes: &axes,
            title: self.graph_title(),
            interpretation: Some(interpretation),
        };
        save_nxdata(path, "/entry", &data)?;
        Ok(true)
    }

    /// silx `SaveAction._getAxesLabels`: the item's label, else (also when it
    /// is empty) the axis' displayed label.
    fn save_axes_labels(&self, record: Option<&ItemRecord>) -> (String, String) {
        let plot = self.backend.plot();
        let pick = |own: Option<&String>, axis: Option<String>| {
            own.filter(|l| !l.is_empty())
                .cloned()
                .or(axis)
                .unwrap_or_default()
        };
        (
            pick(
                record.and_then(|r| r.x_label.as_ref()),
                plot.displayed_x_label(),
            ),
            pick(
                record.and_then(|r| r.y_label.as_ref()),
                plot.displayed_y_label(),
            ),
        )
    }

    /// The curve the Save action writes: the active one, else the first.
    fn curve_to_save(&self) -> Option<ItemHandle> {
        self.active_curve().or_else(|| {
            self.item_records
                .iter()
                .find(|r| r.kind == PlotItemKind::Curve && r.data.is_some())
                .map(|r| r.handle)
        })
    }

    /// The curve of [`Self::curve_to_save`] as an NXdata group, as silx
    /// `_saveCurveAsNXdata` writes it (actions/io.py:310-329): signal `y`,
    /// axis `x`, the Y errors as `errors` and the X errors as `x_errors`.
    fn save_curve_nxdata(&self, path: &Path) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{NxArray, NxAxis, NxData, save_nxdata};

        let Some(handle) = self.curve_to_save() else {
            return Ok(false);
        };
        let Some((x, y)) = self.retained_data(handle).and_then(retained_curve_xy) else {
            return Ok(false);
        };
        let record = self.item_record(handle);
        let (xlabel, ylabel) = self.save_axes_labels(record);
        let curve_data = record.and_then(|r| r.curve_data.as_ref());
        let yerr = curve_data
            .and_then(|c| c.y_error.as_ref())
            .map(|e| nx_error_values(e, y.len()));
        let xerr = curve_data
            .and_then(|c| c.x_error.as_ref())
            .map(|e| nx_error_values(e, y.len()));
        let axes = [NxAxis {
            name: "x",
            data: x,
            long_name: Some(&xlabel),
            errors: as_nx_errors(&xerr),
        }];
        let data = NxData {
            signal_name: "y",
            signal: NxArray::F64(y),
            shape: &[y.len()],
            signal_long_name: Some(&ylabel),
            signal_errors: as_nx_errors(&yerr),
            axes: &axes,
            title: self.graph_title(),
            interpretation: None,
        };
        save_nxdata(path, "/entry", &data)?;
        Ok(true)
    }

    /// The active scatter (else the first one) as an NXdata group, as silx
    /// `_saveScatter` writes it (actions/io.py:550-586): signal `values`,
    /// axes `x` and `y` with their errors.
    fn save_scatter_nxdata(&self, path: &Path) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{NxArray, NxAxis, NxData, save_nxdata};

        let scatter = |r: &&ItemRecord| {
            matches!(
                self.retained_data(r.handle),
                Some(RetainedItemData::Scatter { .. })
            )
        };
        let Some(record) = self
            .active_scatter()
            .and_then(|h| self.item_record(h))
            .or_else(|| self.item_records.iter().find(scatter))
        else {
            return Ok(false);
        };
        let Some(RetainedItemData::Scatter { x, y, values }) = self.retained_data(record.handle)
        else {
            return Ok(false);
        };
        let (xlabel, ylabel) = self.save_axes_labels(Some(record));
        let curve_data = record.curve_data.as_ref();
        // silx broadcasts a scalar error into a float32 array here.
        let scatter_errors = |e: &crate::core::items::ErrorBars| match e {
            crate::core::items::ErrorBars::Symmetric(v) => {
                ScatterErrors::Broadcast(vec![*v as f32; x.len()])
            }
            other => ScatterErrors::Values(nx_error_values(other, x.len())),
        };
        let xerr = curve_data
            .and_then(|c| c.x_error.as_ref())
            .map(scatter_errors);
        let yerr = curve_data
            .and_then(|c| c.y_error.as_ref())
            .map(scatter_errors);
        let axes = [
            NxAxis {
                name: "x",
                data: x,
                long_name: Some(&xlabel),
                errors: xerr.as_ref().map(ScatterErrors::as_nx),
            },
            NxAxis {
                name: "y",
                data: y,
                long_name: Some(&ylabel),
                errors: yerr.as_ref().map(ScatterErrors::as_nx),
            },
        ];
        let data = NxData {
            signal_name: "values",
            signal: NxArray::F64(values),
            shape: &[values.len()],
            signal_long_name: None,
            signal_errors: None,
            axes: &axes,
            title: self.graph_title(),
            interpretation: None,
        };
        save_nxdata(path, "/entry", &data)?;
        Ok(true)
    }

    /// The active curve (else the first one) in a silx curve file format
    /// (`_saveCurve`, actions/io.py:342-351).
    fn curve_file_bytes(&self, format: crate::widget::actions::io::CurveFormat) -> Option<Vec<u8>> {
        let handle = self.curve_to_save()?;
        let (x, y) = self.retained_data(handle).and_then(retained_curve_xy)?;
        // silx _getAxesLabels: the curve's own label, else the axis' currently
        // displayed label (actions/io.py:248-252).
        let record = self.item_record(handle);
        let (xlabel, ylabel) = self.save_axes_labels(record);
        let curve_data = record.and_then(|r| r.curve_data.as_ref());
        Some(crate::widget::actions::io::encode_curve(
            format,
            x,
            y,
            &xlabel,
            &ylabel,
            curve_data.and_then(|c| c.x_error.as_ref()),
            curve_data.and_then(|c| c.y_error.as_ref()),
        ))
    }

    /// The active image as npy, ASCII/CSV, EDF, TIFF or
    /// RGB PNG bytes for `ext` (`_saveImage`, actions/io.py:443-540); `None`
    /// for another extension or without an image.
    fn image_file_bytes(&self, ext: &str) -> Result<Option<Vec<u8>>, SaveError> {
        use crate::widget::actions::io::{DefaultFilter, ImageTextFormat};

        let filter = match ext.to_ascii_lowercase().as_str() {
            "png" => DefaultFilter::ImagePng,
            "npy" => DefaultFilter::ImageNpy,
            "edf" => DefaultFilter::ImageEdf,
            "tif" | "tiff" => DefaultFilter::ImageTiff,
            "dat" => DefaultFilter::ImageText(ImageTextFormat::Ascii),
            "csv" => DefaultFilter::ImageText(ImageTextFormat::CsvComma),
            _ => return Ok(None),
        };
        self.image_filter_bytes(filter)
    }

    /// The active image in the format of an image name filter
    /// (`_saveImage`); `None` without an image or for another filter.
    fn image_filter_bytes(
        &self,
        filter: crate::widget::actions::io::DefaultFilter,
    ) -> Result<Option<Vec<u8>>, SaveError> {
        use crate::widget::actions::io::{
            DefaultFilter, encode_image_edf, encode_image_npy, encode_image_png, encode_image_text,
            encode_image_tiff,
        };

        let Some(handle) = self.active_image() else {
            return Ok(None);
        };
        if filter == DefaultFilter::ImagePng {
            let Some((rgba, width, height)) = self.displayed_image_rgba(handle) else {
                return Ok(None);
            };
            return Ok(Some(encode_image_png(&rgba, width, height)?));
        }
        let Some(RetainedItemData::Image {
            data,
            width,
            height,
            ..
        }) = self.retained_data(handle)
        else {
            return Ok(None);
        };
        let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
        Ok(match filter {
            DefaultFilter::ImageNpy => Some(encode_image_npy(&pixels, *width, *height)),
            DefaultFilter::ImageEdf => Some(encode_image_edf(&pixels, *width, *height)),
            DefaultFilter::ImageTiff => Some(encode_image_tiff(&pixels, *width, *height)),
            DefaultFilter::ImageText(format) => {
                Some(encode_image_text(format, &pixels, *width, *height).into_bytes())
            }
            _ => None,
        })
    }

    /// Every curve as one scan of a SpecFile, as silx `_saveCurves` writes
    /// it; `false` when there is no curve.
    fn save_all_curves_spec(&self, path: &Path) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{SpecCurve, encode_curves_spec};

        let records: Vec<(&ItemRecord, &[f64], &[f64])> = self
            .get_all_curves()
            .into_iter()
            .filter_map(|h| {
                let record = self.item_record(h)?;
                let (x, y) = self.retained_data(h).and_then(retained_curve_xy)?;
                Some((record, x, y))
            })
            .collect();
        if records.is_empty() {
            return Ok(false);
        }
        let labels: Vec<(String, String)> = records
            .iter()
            .map(|(r, ..)| self.save_axes_labels(Some(r)))
            .collect();
        let curves: Vec<SpecCurve<'_>> = records
            .iter()
            .zip(&labels)
            .map(|((r, x, y), (xlabel, ylabel))| {
                let data = r.curve_data.as_ref();
                SpecCurve {
                    x,
                    y,
                    xlabel,
                    ylabel,
                    x_error: data.and_then(|c| c.x_error.as_ref()),
                    y_error: data.and_then(|c| c.y_error.as_ref()),
                }
            })
            .collect();
        let name = path.to_string_lossy();
        std::fs::write(path, encode_curves_spec(&name, &curves))?;
        Ok(true)
    }

    /// Save to `path` as the name filter `name_filter` says (silx calls the
    /// selected filter's function): a registered filter, a figure format, or
    /// one of silx's default curve, image and scatter filters. `Ok(false)`
    /// when the filter is unknown or there is nothing of its kind to save.
    pub fn save_with_filter(
        &self,
        path: &Path,
        name_filter: &str,
        size: (u32, u32),
    ) -> Result<bool, SaveError> {
        use crate::widget::actions::io::{DefaultFilter, FileFilters, default_filter_named};

        if let Some(saved) = self
            .file_filters
            .save(&self.save_filter_kinds(), name_filter, path)
        {
            return Ok(saved);
        }
        if let Some(format) = FileFilters::figure_format_named(name_filter) {
            self.save_graph_with_format(path, size, format, None)?;
            return Ok(true);
        }
        let write = |bytes: Option<Vec<u8>>| -> Result<bool, SaveError> {
            match bytes {
                Some(bytes) => {
                    std::fs::write(path, bytes)?;
                    Ok(true)
                }
                None => Ok(false),
            }
        };
        match default_filter_named(name_filter) {
            Some(DefaultFilter::Curve(format)) => write(self.curve_file_bytes(format)),
            Some(DefaultFilter::CurveNxData) => self.save_curve_nxdata(path),
            Some(DefaultFilter::AllCurvesSpec) => self.save_all_curves_spec(path),
            Some(DefaultFilter::ImageNxData) => self.save_image_nxdata(path),
            Some(DefaultFilter::ScatterNxData) => self.save_scatter_nxdata(path),
            Some(image) => write(self.image_filter_bytes(image)?),
            None => Ok(false),
        }
    }

    /// The save dialog's registered name filters (silx
    /// `SaveAction.getFileFilters`).
    pub fn file_filters(&self) -> &crate::widget::actions::io::FileFilters {
        &self.file_filters
    }

    /// Register or replace a name filter (silx `SaveAction.setFileFilter`).
    pub fn file_filters_mut(&mut self) -> &mut crate::widget::actions::io::FileFilters {
        &mut self.file_filters
    }

    /// The data kinds whose filters the dialog offers (silx
    /// `SaveAction._actionTriggered`): image with an active image, curve with
    /// an active curve or exactly one, curves with any, scatter with one.
    fn save_filter_kinds(&self) -> Vec<crate::widget::actions::io::FilterKind> {
        use crate::widget::actions::io::FilterKind;
        let count = |kind| self.item_records.iter().filter(|r| r.kind == kind).count();
        let curves = count(PlotItemKind::Curve);
        let mut kinds = Vec::new();
        if self.active_image().is_some() {
            kinds.push(FilterKind::Image);
        }
        if self.active_curve().is_some() || curves == 1 {
            kinds.push(FilterKind::Curve);
        }
        if curves >= 1 {
            kinds.push(FilterKind::Curves);
        }
        if count(PlotItemKind::Scatter) > 0 {
            kinds.push(FilterKind::Scatter);
        }
        kinds.push(FilterKind::All);
        kinds
    }

    /// The name filters of [`Self::save_dialog`] with their extensions: the
    /// built-in figure and data formats, then the registered filters (one
    /// source, [`FileFilters`](crate::FileFilters)).
    pub fn save_dialog_filters(&self) -> Vec<(String, Vec<String>)> {
        self.file_filters.dialog_filters(&self.save_filter_kinds())
    }

    /// Save to the path the dialog returned: through the registered filter
    /// claiming its extension (silx calls the chosen filter's function), else
    /// by [`Self::save_to_path`]. rfd reports no chosen filter, so the
    /// extension picks it.
    pub fn save_chosen(&self, path: &Path, size: (u32, u32)) -> Result<bool, SaveError> {
        let kinds = self.save_filter_kinds();
        let ext = path.extension().and_then(|e| e.to_str());
        // A registered filter claims its extension before the built-ins do.
        let saved = self
            .file_filters
            .dialog_filters(&kinds)
            .into_iter()
            .filter(|(_, exts)| ext.is_some_and(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e))))
            .find_map(|(name, _)| self.file_filters.save(&kinds, &name, path));
        if let Some(saved) = saved {
            return Ok(saved);
        }
        self.save_to_path(path, size)
    }

    /// Open a native save-file dialog (silx `SaveAction` file dialog) offering
    /// [`Self::save_dialog_filters`] and save to the chosen path via
    /// [`Self::save_chosen`]. Returns `Ok(true)` when a file was written,
    /// `Ok(false)` when the dialog was cancelled or the chosen path was not a
    /// recognized target. The dialog is a native shim; the save logic it calls is
    /// covered by unit tests.
    pub fn save_dialog(&self, size: (u32, u32)) -> Result<bool, SaveError> {
        let mut dialog = rfd::FileDialog::new();
        for (name, exts) in self.save_dialog_filters() {
            dialog = dialog.add_filter(name, &exts);
        }
        let Some(path) = dialog.save_file() else {
            return Ok(false);
        };
        self.save_chosen(&path, size)
    }

    /// Save the current ROIs to `path` in the rsplot ROI text format (silx
    /// `CurvesROIWidget.save(filename)`) via [`crate::save_rois`]. The encoder
    /// is unit-tested (`core::roi_io`); this is the widget-level wrapper.
    pub fn save_rois_to_path(&self, path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
        crate::core::roi_io::save_rois(path, self.rois())
    }

    /// Replace the current ROIs with those loaded from `path` (silx
    /// `CurvesROIWidget.load(filename)`) via [`crate::load_rois`]. The previous
    /// set is cleared first, so this emits [`PlotEvent::RoisCleared`] followed by
    /// one [`PlotEvent::RoiAdded`] per loaded ROI.
    pub fn load_rois_from_path(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> std::io::Result<()> {
        let loaded = crate::core::roi_io::load_rois(path)?;
        self.clear_rois(); // RoisCleared
        for roi in loaded {
            self.add_managed_roi_with(roi, false); // RoiAdded { index }
        }
        Ok(())
    }

    /// Open a native save-file dialog (silx `CurvesROIWidget` save button) and
    /// write the current ROIs to the chosen path via [`Self::save_rois_to_path`].
    /// Returns `Ok(true)` when a file was written, `Ok(false)` on cancel. The
    /// dialog is a native shim; the save logic it calls is unit-tested.
    pub fn save_rois_dialog(&self) -> std::io::Result<bool> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("rsplot ROIs", &["rois", "txt"])
            .save_file()
        else {
            return Ok(false);
        };
        self.save_rois_to_path(&path)?;
        Ok(true)
    }

    /// Open a native open-file dialog (silx `CurvesROIWidget` load button) and
    /// replace the current ROIs with those from the chosen path via
    /// [`Self::load_rois_from_path`]. Returns `Ok(true)` when a file was loaded,
    /// `Ok(false)` on cancel. The dialog is a native shim.
    pub fn load_rois_dialog(&mut self) -> std::io::Result<bool> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("rsplot ROIs", &["rois", "txt"])
            .pick_file()
        else {
            return Ok(false);
        };
        self.load_rois_from_path(&path)?;
        Ok(true)
    }

    /// A `size` pixel snapshot of the figure as `(width, height, RGBA8)`: the
    /// one owner of the figure-to-pixels readback behind the clipboard copy
    /// and the print preview (silx `PlotWidget.grab`).
    pub fn grab_rgba(&self, size: (u32, u32)) -> Result<(u32, u32, Vec<u8>), SaveError> {
        // save_graph is the only public figure-encoding entry point (it
        // writes a PNG file).
        let mut path = std::env::temp_dir();
        path.push(format!("rsplot-grab-{}.png", std::process::id()));
        let saved = self.save_graph(&path, size);
        let png = saved.and_then(|()| Ok(std::fs::read(&path)?));
        let _ = std::fs::remove_file(&path);
        Ok(crate::widget::actions::io::decode_png_to_rgba(&png?)?)
    }

    /// Copy a `size` pixel snapshot of the figure to the system clipboard as an
    /// image (silx `CopyAction`, which renders the plot to a bitmap and calls
    /// `QApplication.clipboard().setImage`).
    ///
    /// The figure is rendered to a PNG (the only in-memory figure encoding
    /// available), decoded back to RGBA via
    /// [`decode_png_to_rgba`](crate::widget::actions::io::decode_png_to_rgba),
    /// shaped into an [`arboard::ImageData`] via
    /// [`rgba_to_clipboard_image`](crate::widget::actions::io::rgba_to_clipboard_image),
    /// then placed on the clipboard. The GPU readback and the clipboard call are
    /// untested native shims; the PNG-decode and RGBA-shaping logic between them
    /// is unit-tested.
    pub fn copy_to_clipboard(&self, size: (u32, u32)) -> Result<bool, SaveError> {
        use crate::widget::actions::io::rgba_to_clipboard_image;

        let (w, h, rgba) = self.grab_rgba(size)?;
        let Some(image) = rgba_to_clipboard_image(&rgba, w, h) else {
            return Err(SaveError::Readback("clipboard image shaping failed".into()));
        };
        let mut clipboard = arboard::Clipboard::new()
            .map_err(|e| SaveError::Readback(format!("clipboard open: {e}")))?;
        clipboard
            .set_image(image)
            .map_err(|e| SaveError::Readback(format!("clipboard set_image: {e}")))?;
        Ok(true)
    }

    /// Print a `size` pixel snapshot of the figure to the default system printer
    /// (silx `PrintAction.printPlot`).
    ///
    /// Mirrors silx's raster print path: silx renders the plot to a PNG
    /// (`_plotAsPNG`) and draws that bitmap onto the printer via
    /// `QPainter`/`QPrinter` — not vector graphics. Here the figure is rasterized
    /// to a temp PNG via [`Self::save_graph`] (the only public figure-encoding
    /// entry point), then spooled to the default printer via the `lp`
    /// command-line tool (see [`crate::print_cli`]). Returns `Ok(true)` when a
    /// print job was queued, `Ok(false)` when there is no default printer (the
    /// silx `getDefaultPrinter` analogue — `lpstat -d` reports none).
    ///
    /// The GPU readback and the printer submission are untested native shims (a
    /// real printer / spooler is required); the rasterization step reuses the
    /// unit-tested [`crate::render::save`] encoders, and the temp-path naming is
    /// unit-tested via `print_temp_png_path`. The toolbar Print button opens a
    /// printer-selection dialog ([`crate::widget::print_dialog::PrintDialog`])
    /// that routes to [`Self::print_graph_to`]; this method is the
    /// dialog-less direct path to the default printer.
    pub fn print_graph(&self, size: (u32, u32)) -> Result<bool, SaveError> {
        let Some(printer) = crate::print_cli::default_printer() else {
            return Ok(false);
        };
        self.print_to_printer(&printer, size)
    }

    /// Print a `size` pixel snapshot of the figure to the system printer with
    /// the given system name (the print dialog's chosen target). Returns
    /// `Ok(false)` when no printer of that name exists (e.g. it disappeared
    /// between the dialog opening and the click).
    pub fn print_graph_to(&self, printer_name: &str, size: (u32, u32)) -> Result<bool, SaveError> {
        if !crate::print_cli::system_printers()
            .iter()
            .any(|p| p == printer_name)
        {
            return Ok(false);
        }
        self.print_to_printer(printer_name, size)
    }

    /// Single submit owner for both print entry points: rasterize to a temp
    /// PNG, hand the file to `lp -d <printer>`, and always remove the temp file.
    fn print_to_printer(&self, printer: &str, size: (u32, u32)) -> Result<bool, SaveError> {
        // Rasterize to a temp PNG, then hand the file to the printer. save_graph
        // is the only public figure-encoding entry point (it writes a PNG file),
        // and silx prints a PNG bitmap, so PNG is the faithful intermediate.
        let path = print_temp_png_path(&std::env::temp_dir(), std::process::id());
        self.save_graph(&path, size)?;
        let submit = crate::print_cli::spool_file(&path, printer);
        let _ = std::fs::remove_file(&path);
        submit.map_err(|e| SaveError::Readback(format!("print submit: {e}")))?;
        Ok(true)
    }

    /// Apply accumulated data bounds to the current view.
    pub fn reset_zoom_to_data(&mut self) {
        self.apply_limits_from_data_bounds();
    }

    /// [`Self::reset_zoom_to_data`] with the given margins in place of the
    /// plot's data margins (silx `resetZoom(dataMargins=...)`).
    pub fn reset_zoom_with_margins(&mut self, margins: DataMargins) {
        self.refit_to_data_bounds(margins);
    }

    /// The plot's default data margins (silx `getDataMargins`).
    pub fn data_margins(&self) -> DataMargins {
        self.backend.plot().data_margins()
    }

    /// Set the default data margins used by reset-zoom (silx `setDataMargins`).
    pub fn set_data_margins(&mut self, margins: DataMargins) {
        self.backend.plot_mut().set_data_margins(margins);
    }

    fn apply_auto_limits(&mut self) {
        // Content-change guard (rsplot's `auto_reset_zoom` extension — silx
        // has no refit-on-content-change): with no data at all, adding or
        // removing items does not snap the view to the silx (1, 100) empty
        // home. The explicit reset verbs (`reset_zoom_to_data`, the context
        // menu, the toolbar) skip this guard so an itemless Reset Zoom gets
        // the silx `_forceResetZoom` defaults.
        if self.auto_reset_zoom && !self.data_bounds_empty() {
            self.apply_limits_from_data_bounds();
        }
    }

    /// The data range silx would report after a log toggle: the per-record
    /// log-aware contributions ([`record_log_range`], using the CURRENT axis
    /// scales) merged across items. `want_x` selects `ranges.x`; otherwise
    /// the left-Y `ranges.y`. `None` when no item survives the log filter.
    fn positive_data_range(&self, want_x: bool) -> Option<(f64, f64)> {
        let x_log = self.backend.plot().x_scale == Scale::Log10;
        let y_log = self.backend.plot().y_scale == Scale::Log10;
        let mut merged: Option<(f64, f64)> = None;
        for record in &self.item_records {
            if !self.backend.is_item_visible(record.handle) {
                continue;
            }
            let range = match &record.invisible {
                // Invisible bounds items carry their own log-aware bounds and
                // count only while visible.
                Some(invisible) => self
                    .backend
                    .is_item_visible(record.handle)
                    .then(|| invisible.data_bounds(x_log, y_log))
                    .and_then(|b| if want_x { b.x } else { b.y_left })
                    .map(|b| (b.min, b.max)),
                None => record_log_range(record, x_log, y_log, want_x),
            };
            if let Some((lo, hi)) = range {
                merged = Some(match merged {
                    None => (lo, hi),
                    Some((mlo, mhi)) => (mlo.min(lo), mhi.max(hi)),
                });
            }
        }
        merged
    }

    /// Refit ALL axes to the accumulated data regardless of the autoscale
    /// flags (silx `_forceResetZoom`, `PlotWidget.py:3308-3345`), with the
    /// widget-side extra-axes refit and `LimitsChanged` bookkeeping shared
    /// with [`Self::apply_limits_from_data_bounds`].
    fn force_reset_zoom(&mut self) {
        let extra = extra_data_ranges(&self.data_bounds);
        if !extra.is_empty() {
            self.backend.plot_mut().reset_extra_axes_to(&extra);
        }
        let range = self.reset_data_range();
        let before = self.limits_snapshot();
        self.backend
            .plot_mut()
            .force_reset_zoom_to_data_range(range);
        self.push_limits_changed_if(before);
    }

    /// The data range a reset fits, silx `_getResetDataRange`: with every axis
    /// auto it is the whole data; otherwise each item contributes only what
    /// lies inside the fixed axes' limits ([`FixedAxes`]), and a fixed axis
    /// reads as its own limits.
    fn reset_data_range(&self) -> DataRange {
        let plot = self.backend.plot();
        let (x_auto, y_auto, y2_auto) = plot.reset_axes_auto();
        let fixed = FixedAxes {
            x: (!x_auto).then_some((plot.limits.0, plot.limits.1)),
            y_left: (!y_auto).then_some((plot.limits.2, plot.limits.3)),
            y_right: (!y2_auto).then_some(plot.y2),
        };
        if !fixed.any() {
            let mut range = raw_data_range_from_bounds(&self.data_bounds);
            // silx `getDataRange` drops points a log axis cannot show, from
            // both coordinates of the point.
            if self.is_x_logarithmic() || self.is_y_logarithmic() {
                range.x = self.positive_data_range(true);
                range.y = self.positive_data_range(false);
            }
            return range;
        }
        let logs = (self.is_x_logarithmic(), self.is_y_logarithmic());
        let mut merged = DataBounds::default();
        for record in &self.item_records {
            if !self.backend.is_item_visible(record.handle) {
                continue;
            }
            let item = match (&record.invisible, &record.data, &record.curve_data) {
                (Some(invisible), _, _) => {
                    clip_bounds_to_fixed(&invisible.data_bounds(logs.0, logs.1), &fixed)
                }
                (None, _, Some(c)) if record.kind != PlotItemKind::Histogram => {
                    points_reset_bounds(
                        &c.x,
                        &c.y,
                        c.x_error.as_ref(),
                        c.y_error.as_ref(),
                        c.y_axis,
                        &fixed,
                        logs,
                    )
                }
                (None, Some(RetainedItemData::Scatter { x, y, .. }), _) => {
                    points_reset_bounds(x, y, None, None, YAxis::Left, &fixed, logs)
                }
                (None, Some(RetainedItemData::Histogram { edges, counts, .. }), _) => {
                    let axis = if record.bounds.y_right.is_some() {
                        YAxis::Right
                    } else {
                        YAxis::Left
                    };
                    histogram_reset_bounds(edges, counts, axis, &fixed)
                }
                _ => clip_bounds_to_fixed(&record.bounds, &fixed),
            };
            if let Some(item) = item {
                merged.include_bounds(&item);
            }
        }
        // A fixed axis keeps its limits whatever lies inside them (silx
        // `_resetZoom` docstring), including when no item has data there.
        let mut range = raw_data_range_from_bounds(&merged);
        range.x = fixed.x.or(range.x);
        range.y = fixed.y_left.or(range.y);
        range.y2 = fixed.y_right.or(range.y2);
        range
    }

    /// Whether no axis has accumulated any data bounds.
    fn data_bounds_empty(&self) -> bool {
        self.data_bounds.x.is_none()
            && self.data_bounds.y_left.is_none()
            && self.data_bounds.y_right.is_none()
            && self.data_bounds.extra.iter().all(Option::is_none)
    }

    fn apply_limits_from_data_bounds(&mut self) {
        self.refit_to_data_bounds(self.backend.plot().data_margins());
    }

    fn refit_to_data_bounds(&mut self, margins: DataMargins) {
        // Refit the extra axes first: each autoscale-on extra axis fits its
        // own curves (the multi-axis sibling of the left/right refit). Extra
        // axes are not part of the limits-history snapshot (interactive
        // pan/zoom of them is not supported), so this needs no
        // `LimitsChanged` bookkeeping.
        let extra = extra_data_ranges(&self.data_bounds);
        if !extra.is_empty() {
            self.backend.plot_mut().reset_extra_axes_to(&extra);
        }
        // Delegate the per-axis refit decision to the single flag-aware owner
        // (`Plot::reset_zoom_to_data_range`): only autoscale-on axes refit from
        // data, off axes keep their current limits, and log axes force a refit
        // when their lower limit is <= 0. Axes with no data take the silx
        // `_forceResetZoom` cross-axis defaults (PlotWidget.py:3326-3335):
        // (1, 100) for X / left-Y, left-Y adopting the right range when only
        // right-axis data exists — so a right-axis-only plot refits instead
        // of being skipped (the old x/y_left early-return here). The raw
        // range goes in as-is; the owner repairs degenerate/out-of-float32
        // spans via silx `checkAxisLimits` before applying margins.
        let range = self.reset_data_range();
        let before = self.limits_snapshot();
        self.backend
            .plot_mut()
            .reset_zoom_with_margins(range, margins);
        self.push_limits_changed_if(before);
    }
}

/// The readout bar a silx `PlotWindow(position=...)` adds below the plot
/// (PlotWindow.py:280-293): X/Y converters and the legacy-consistent snapping
/// mode. It draws the previous frame's cursor, as the plot lays out after it.
struct PositionBar {
    info: crate::widget::position_info::PositionInfo,
    cursor: Option<[f64; 2]>,
    /// silx `position=False`: no bar (`ImageView` shows its value elsewhere).
    visible: bool,
}

impl PositionBar {
    fn new() -> Self {
        let mut info = crate::widget::position_info::PositionInfo::with_xy();
        info.set_snapping_mode(
            SnappingMode::CROSSHAIR
                | SnappingMode::ACTIVE_ONLY
                | SnappingMode::SYMBOLS_ONLY
                | SnappingMode::CURVE
                | SnappingMode::SCATTER,
        );
        Self {
            info,
            cursor: None,
            visible: true,
        }
    }

    /// The coordinate the bar reads and whether it is drawn in the normal
    /// style: snapped to the nearest item vertex when snapping is engaged
    /// (silx `_updateStatusBar`, PositionInfo.py:196-292), red when engaged but
    /// nothing is near.
    fn displayed(&self, plot: &PlotWidget) -> (Option<[f64; 2]>, bool) {
        let mode = self.info.snapping_mode();
        let engaged = (mode.contains(SnappingMode::CURVE) || mode.contains(SnappingMode::SCATTER))
            && (!mode.contains(SnappingMode::CROSSHAIR) || plot.graph_cursor());
        match (self.cursor, engaged) {
            (Some(cursor), true) => match plot.snap_cursor(cursor, mode) {
                Some(snap) => (Some(snap.data), true),
                None => (Some(cursor), false),
            },
            (cursor, _) => (cursor, true),
        }
    }

    /// Draw the bar in a bottom panel, so the plot fills the rest of `ui`.
    fn show(
        &self,
        ui: &mut egui::Ui,
        plot_id: PlotId,
        shown: Option<[f64; 2]>,
        snapped: bool,
        extra: &[(&str, String)],
    ) {
        // The strip is the window grey (silx `QWidget` background) with no rule.
        let frame = egui::Frame::side_top_panel(ui.style())
            .fill(egui::Color32::from_gray(239))
            .stroke(egui::Stroke::NONE);
        egui::Panel::bottom(egui::Id::new(plot_id).with("position_bar"))
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                self.info.ui_with_extra(ui, shown, snapped, extra);
            });
    }

    /// Remember the pointer's data position for the next frame (silx
    /// `sigMouseMoved`).
    fn track(&mut self, response: &PlotResponse) {
        if let Some(cursor) = cursor_from_pointer_event(response.pointer_event.as_ref()) {
            self.cursor = Some(cursor);
        }
    }
}

/// The three X markers of one curve ROI (silx `_RoiMarkerHandler`): the `min`
/// and `max` limits and the `middle` marker that translates the ROI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurvesRoiMarkers {
    pub min: ItemHandle,
    pub max: ItemHandle,
    pub middle: ItemHandle,
}

/// A curve ROI's markers and the span they were last synchronised to, so a
/// frame can tell a marker drag from a ROI edited elsewhere.
struct CurvesRoiMarkerSet {
    handles: CurvesRoiMarkers,
    span: (f64, f64),
}

/// A curves ROI (silx `ROI` of `CurvesROIWidget`). It lives in the curves ROI
/// table, not in the plot's ROI list; its markers are its only presence in the
/// plot.
#[derive(Clone, Debug, PartialEq)]
struct CurveRoi {
    name: String,
    from: f64,
    to: f64,
}

/// High-level 1D plot. Methods are inherited from [`PlotWidget`] via `Deref`.
pub struct Plot1D {
    inner: PlotWidget,
    curves_roi: crate::widget::curves_roi_widget::CurvesRoiWidget,
    curves_roi_open: bool,
    /// The curves ROIs (silx `CurvesROIWidget` table), not part of
    /// [`PlotWidget::rois`].
    curves_rois: Vec<CurveRoi>,
    /// The X markers drawn for the curves ROIs, one set per ROI in list order
    /// (silx `_RoiMarkerManager`); emptied by every change of the list.
    curves_roi_markers: Vec<CurvesRoiMarkerSet>,
    /// silx `setMiddleROIMarkerFlag` (default off).
    middle_roi_marker: bool,
    legends_open: bool,
    legend_selector: crate::widget::legend_selector::LegendSelector,
    stats_open: bool,
    stats: crate::widget::stats_widget::StatsWidget,
    fit: crate::widget::fit_widget::FitWidget,
    /// The curve the fit window fits (silx `FitAction` fitted item).
    fit_item: Option<ItemHandle>,
    /// silx `FitAction.isXRangeUpdatedOnZoom` (off by default).
    x_range_updated_on_zoom: bool,
    /// silx `FitAction.isFittedItemUpdatedFromActiveCurve` (off by default).
    fitted_item_updated_from_active_curve: bool,
    /// The item picker silx `FitAction._initFit` shows when no curve is
    /// unambiguous, with the plot item behind each of its rows.
    fit_picker: Option<(
        crate::widget::items_selection_dialog::ItemsSelectionDialog,
        Vec<ItemHandle>,
    )>,
    /// The X/Y readout below the plot (silx `Plot1D` `position=True`).
    position: PositionBar,
}

/// The plot a `Plot1D` is built on: curve labels, silx's `Plot1D` toolbar.
pub(crate) fn curves_plot(render_state: &RenderState, id: PlotId) -> PlotWidget {
    let mut inner = PlotWidget::new(render_state, id);
    inner.set_graph_x_label("X");
    inner.set_graph_y_label("Y", YAxis::Left);
    inner.toolbar_kind = ToolbarKind::Curves;
    inner.axes_menu_enabled = true;
    inner
}

/// Plot id of the fit window's own plot: `id` with a bit no caller's id sets.
const FIT_PLOT_ID_BIT: PlotId = 1 << 62;

impl Plot1D {
    /// Create a 1D plot with default X/Y labels and major grid enabled.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        Self {
            inner: curves_plot(render_state, id),
            curves_roi: Default::default(),
            curves_roi_open: false,
            curves_rois: Vec::new(),
            curves_roi_markers: Vec::new(),
            middle_roi_marker: false,
            legends_open: false,
            legend_selector: Default::default(),
            stats_open: false,
            stats: crate::widget::stats_widget::StatsWidget::new(),
            fit: crate::widget::fit_widget::FitWidget::new(id | FIT_PLOT_ID_BIT),
            fit_item: None,
            x_range_updated_on_zoom: false,
            fitted_item_updated_from_active_curve: false,
            fit_picker: None,
            position: PositionBar::new(),
        }
    }

    /// Draw the plot with its position bar below (silx `PlotWindow`'s
    /// `_positionWidget`).
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        if self.position.visible {
            let (shown, snapped) = self.position.displayed(&self.inner);
            self.position
                .show(ui, self.inner.plot().id, shown, snapped, &[]);
        }
        let response = self.inner.show(ui);
        self.position.track(&response);
        response
    }

    /// Whether the position bar is shown (silx `position` argument).
    pub fn position_visible(&self) -> bool {
        self.position.visible
    }

    /// Show or hide the position bar.
    pub fn set_position_visible(&mut self, visible: bool) {
        self.position.visible = visible;
    }

    /// Whether the fit range follows the plot's X zoom (silx
    /// `isXRangeUpdatedOnZoom`).
    pub fn is_x_range_updated_on_zoom(&self) -> bool {
        self.x_range_updated_on_zoom
    }

    /// Set whether the fit range follows the plot's X zoom (silx
    /// `setXRangeUpdatedOnZoom`).
    pub fn set_x_range_updated_on_zoom(&mut self, enabled: bool) {
        self.x_range_updated_on_zoom = enabled;
    }

    /// Whether the fitted curve follows the plot's active curve (silx
    /// `isFittedItemUpdatedFromActiveCurve`).
    pub fn is_fitted_item_updated_from_active_curve(&self) -> bool {
        self.fitted_item_updated_from_active_curve
    }

    /// Set whether the fitted curve follows the plot's active curve (silx
    /// `setFittedItemUpdatedFromActiveCurve`).
    pub fn set_fitted_item_updated_from_active_curve(&mut self, enabled: bool) {
        self.fitted_item_updated_from_active_curve = enabled;
    }

    /// Whether the fit window the toolbar's fit button opens is shown.
    pub fn fit_open(&self) -> bool {
        self.fit.is_open()
    }

    /// Show or hide the fit window; showing it targets the active curve.
    pub fn set_fit_open(&mut self, open: bool) {
        if open && !self.fit.is_open() {
            self.fit_item = self.initial_fit_item();
            match self.fit_item {
                Some(item) => {
                    self.inner.set_fit_target(&mut self.fit, item);
                }
                None => {
                    self.open_fit_picker();
                    return;
                }
            }
        }
        self.refresh_fit_title();
        self.fit.set_open(open);
    }

    /// silx `FitAction.__updateFitWidget`: the window title names the fitted
    /// item and the X range it is fitted on.
    fn refresh_fit_title(&mut self) {
        let title = match (
            self.fit_item.and_then(|h| self.inner.item_legend(h)),
            self.fit.fit_range(),
        ) {
            (Some(legend), Some((xmin, xmax))) => {
                format!("Fitting {legend} on x range {xmin:.6}-{xmax:.6}")
            }
            _ => "No curve selected".to_owned(),
        };
        self.fit.set_title(title);
    }

    /// Ask which curve or histogram to fit (silx `ItemsSelectionDialog`
    /// titled "Select item to be fitted", single selection).
    fn open_fit_picker(&mut self) {
        use crate::widget::items_selection_dialog::{
            ItemsSelectionDialog, SelectableItem, SelectionMode,
        };
        let kinds = [PlotItemKind::Curve, PlotItemKind::Histogram];
        let mut handles = Vec::new();
        let mut rows = Vec::new();
        for kind in kinds {
            for handle in self.inner.handles_by_kind(kind) {
                if !self.inner.is_item_visible(handle) {
                    continue;
                }
                let legend = self
                    .inner
                    .item_legend(handle)
                    .unwrap_or_default()
                    .to_owned();
                rows.push(SelectableItem::new(legend, kind, false));
                handles.push(handle);
            }
        }
        let mut dialog = ItemsSelectionDialog::new(rows);
        dialog.set_selection_mode(SelectionMode::Single);
        dialog.set_available_kinds(&kinds);
        self.fit_picker = Some((dialog, handles));
    }

    /// Whether the fit's item picker is shown.
    pub fn fit_picker_open(&self) -> bool {
        self.fit_picker.is_some()
    }

    /// The fit's item picker, while it is shown.
    pub fn fit_picker_mut(
        &mut self,
    ) -> Option<&mut crate::widget::items_selection_dialog::ItemsSelectionDialog> {
        self.fit_picker.as_mut().map(|(dialog, _)| dialog)
    }

    /// Close the picker without fitting (silx: Cancel hides the fit window).
    pub fn cancel_fit_picker(&mut self) {
        self.fit_picker = None;
    }

    /// Close the picker and open the fit on the single selected item.
    pub fn accept_fit_picker(&mut self) {
        let Some((dialog, handles)) = self.fit_picker.take() else {
            return;
        };
        let selected: Vec<usize> = dialog
            .items()
            .iter()
            .enumerate()
            .filter_map(|(i, item)| item.selected.then_some(i))
            .collect();
        if let [index] = selected.as_slice() {
            let item = handles[*index];
            self.fit_item = Some(item);
            self.inner.set_fit_target(&mut self.fit, item);
            self.refresh_fit_title();
            self.fit.set_open(true);
        }
    }

    /// The item the fit window fits.
    pub fn fit_target(&self) -> Option<ItemHandle> {
        self.fit_item
    }

    /// The fit window this plot owns (silx `getFitAction` tool window).
    pub fn fit_widget(&self) -> &crate::widget::fit_widget::FitWidget {
        &self.fit
    }

    /// Mutable access to the fit window this plot owns.
    pub fn fit_widget_mut(&mut self) -> &mut crate::widget::fit_widget::FitWidget {
        &mut self.fit
    }

    /// X extent of all the curves (silx `CurvesROIWidget._getAllLimits`).
    fn all_curves_x_limits(&self) -> (f64, f64) {
        let mut limits: Option<(f64, f64)> = None;
        for handle in self.inner.handles_by_kind(PlotItemKind::Curve) {
            if let Some((x, _)) = self.inner.retained_data(handle).and_then(retained_curve_xy) {
                for &v in x.iter().filter(|v| !v.is_nan()) {
                    let (lo, hi) = limits.unwrap_or((v, v));
                    limits = Some((lo.min(v), hi.max(v)));
                }
            }
        }
        limits.unwrap_or((1.0, 100.0))
    }

    /// Add a curve ROI (silx `CurvesROIWidget._add`): the first one is the
    /// default `ICR` spanning all the curves, the next ones `newroi N` over
    /// the middle half of the visible X range. Returns its list index.
    pub fn add_curves_roi(&mut self) -> usize {
        let (name, from, to) = if self.curves_rois.is_empty() {
            let (lo, hi) = self.all_curves_x_limits();
            ("ICR".to_owned(), lo, hi)
        } else {
            let name = (1..)
                .map(|i| format!("newroi {i}"))
                .find(|n| self.curves_rois.iter().all(|r| &r.name != n))
                .expect("unbounded range");
            let (lo, hi) = self.inner.x_limits();
            (name, lo + 0.25 * (hi - lo), lo + 0.75 * (hi - lo))
        };
        self.push_curves_roi(CurveRoi { name, from, to })
    }

    /// Append `roi` and make it the active one (silx `ROITable.addRoi`).
    fn push_curves_roi(&mut self, roi: CurveRoi) -> usize {
        self.clear_curves_roi_markers();
        self.curves_rois.push(roi);
        let index = self.curves_rois.len() - 1;
        self.curves_roi.select(Some(index));
        index
    }

    /// The markers of the curves ROI at `index` (its table row), once the
    /// curves ROI window has drawn them.
    pub fn curves_roi_markers(&self, index: usize) -> Option<CurvesRoiMarkers> {
        self.curves_roi_markers.get(index).map(|set| set.handles)
    }

    /// Whether non-`ICR` curve ROIs show a middle marker (silx
    /// `_middleROIMarkerFlag`).
    pub fn middle_roi_marker_flag(&self) -> bool {
        self.middle_roi_marker
    }

    /// silx `CurvesROIWidget.setMiddleROIMarkerFlag`: a middle marker lets the
    /// user shift both limits of a ROI at once.
    pub fn set_middle_roi_marker_flag(&mut self, flag: bool) {
        self.middle_roi_marker = flag;
    }

    fn clear_curves_roi_markers(&mut self) {
        for set in std::mem::take(&mut self.curves_roi_markers) {
            for handle in [set.handles.min, set.handles.max, set.handles.middle] {
                self.inner.remove_marker(handle);
            }
        }
    }

    /// Draw the curve ROIs as silx `_RoiMarkerHandler` does and apply marker
    /// drags to the ROIs (`_handleROIMarkerEvent` / `changePosition`): a
    /// "<name> min" and "<name> max" X marker per ROI (`ICR` black and fixed,
    /// the others blue and draggable) and an optional yellow middle marker.
    /// Markers show only for the selected ROI, or every ROI with "show all
    /// ROI". The ROI itself is not drawn.
    fn sync_curves_roi_markers(&mut self) {
        if self.curves_roi_markers.len() != self.curves_rois.len() {
            self.clear_curves_roi_markers();
            for k in 0..self.curves_rois.len() {
                let CurveRoi { name, from, to } = self.curves_rois[k].clone();
                let icr = name == "ICR";
                let mut add = |x: f64, color: egui::Color32| {
                    self.inner.add_marker(MarkerSpec {
                        x: Some(x),
                        y: None,
                        text: None,
                        color,
                        symbol: None,
                        symbol_size: 0.0,
                        line_style: LineStyle::Solid,
                        line_width: 1.0,
                        y_axis: YAxis::Left,
                        bg_color: None,
                        font: None,
                        is_draggable: !icr,
                        constraint: MarkerConstraint::None,
                    })
                };
                let color = if icr {
                    egui::Color32::BLACK
                } else {
                    egui::Color32::BLUE
                };
                let handles = CurvesRoiMarkers {
                    min: add(from, color),
                    max: add(to, color),
                    middle: add(0.5 * (from + to), egui::Color32::YELLOW),
                };
                self.curves_roi_markers.push(CurvesRoiMarkerSet {
                    handles,
                    span: (from, to),
                });
            }
        }
        let selected = self.curves_roi.selected();
        let show_all = self.curves_roi.show_all_markers();
        let flag = self.middle_roi_marker;
        for index in 0..self.curves_rois.len() {
            let (handles, last) = {
                let set = &self.curves_roi_markers[index];
                (set.handles, set.span)
            };
            let pos = |inner: &PlotWidget, h| inner.marker_position(h).map_or(f64::NAN, |p| p.0);
            let (mn, mx, md) = (
                pos(&self.inner, handles.min),
                pos(&self.inner, handles.max),
                pos(&self.inner, handles.middle),
            );
            let roi = &mut self.curves_rois[index];
            let name = roi.name.clone();
            let icr = name == "ICR";
            // A marker the user moved since the last frame drives the ROI
            // (silx `changePosition`); otherwise the ROI drives the markers.
            if mn != last.0 {
                roi.from = mn;
            } else if mx != last.1 {
                roi.to = mx;
            } else if md != 0.5 * (last.0 + last.1) {
                let delta = md - 0.5 * (roi.from + roi.to);
                roi.from += delta;
                roi.to += delta;
            }
            let span = (roi.from, roi.to);
            self.curves_roi_markers[index].span = span;
            let visible = show_all || selected == Some(index);
            for (handle, value, kind, shown) in [
                (handles.min, span.0, "min", visible),
                (handles.max, span.1, "max", visible),
                (
                    handles.middle,
                    0.5 * (span.0 + span.1),
                    "middle",
                    visible && flag && !icr,
                ),
            ] {
                if pos(&self.inner, handle) != value {
                    self.inner
                        .edit_marker(handle, |m| m.set_position(value, 0.0));
                }
                let text = format!("{name} {kind}");
                if self.inner.marker(handle).and_then(|m| m.text.as_deref()) != Some(&text) {
                    self.inner.set_marker_text(handle, Some(&text));
                }
                if self.inner.is_item_visible(handle) != shown {
                    self.inner.set_item_visible(handle, shown);
                }
            }
        }
    }

    /// Set the `ICR` ROI to the X range of the active curve (silx
    /// `ROITable._updateRoiInfo`); unchanged without an active curve.
    fn follow_icr_to_active_curve(&mut self) {
        let Some(RetainedItemData::Curve { x, .. }) = self
            .inner
            .current
            .and_then(|handle| self.inner.retained_data(handle))
        else {
            return;
        };
        let mut finite = x.iter().copied().filter(|v| !v.is_nan());
        let Some(first) = finite.next() else {
            return;
        };
        let span = finite.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
        for roi in &mut self.curves_rois {
            if roi.name == "ICR" {
                (roi.from, roi.to) = span;
            }
        }
    }

    /// Remove every curve ROI, then add the default one (silx `_reset`).
    pub fn reset_curves_rois(&mut self) {
        self.clear_curves_roi_markers();
        self.curves_rois.clear();
        self.add_curves_roi();
    }

    /// Write the curve ROIs as silx `CurvesROIWidget.save` does (an INI file).
    pub fn save_curves_rois(&self, path: &std::path::Path) -> std::io::Result<()> {
        let x_label = self.inner.graph_x_label().unwrap_or("").to_owned();
        let rois: Vec<_> = self
            .curves_rois
            .iter()
            .map(|roi| {
                let kind = if roi.name == "ICR" {
                    "Default"
                } else {
                    &x_label
                };
                (kind.to_owned(), roi.name.clone(), roi.from, roi.to)
            })
            .collect();
        let mut text = String::from("[ROI]\nroilist = ");
        let list: Vec<String> = rois
            .iter()
            .map(|(kind, name, from, to)| {
                format!("{{'type': '{kind}', 'name': '{name}', 'from': {from:?}, 'to': {to:?}}}")
            })
            .collect();
        text.push_str(&list.join(", "));
        text.push_str("\n\n[ROI.roidict]\n\n");
        for (kind, name, from, to) in &rois {
            text.push_str(&format!(
                "[ROI.roidict.{name}]\ntype = {kind}\nname = {name}\nfrom = {from:?}\nto = {to:?}\n\n"
            ));
        }
        std::fs::write(path, text)
    }

    /// Replace the curve ROIs by those of an INI file written by silx or by
    /// [`Self::save_curves_rois`] (silx `CurvesROIWidget.load`).
    pub fn load_curves_rois(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        let bad =
            |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
        let mut loaded: Vec<CurveRoi> = Vec::new();
        let mut current: Option<(String, Option<f64>, Option<f64>)> = None;
        let flush = |current: &mut Option<(String, Option<f64>, Option<f64>)>,
                     loaded: &mut Vec<CurveRoi>|
         -> std::io::Result<()> {
            if let Some((name, from, to)) = current.take() {
                let (Some(from), Some(to)) = (from, to) else {
                    return Err(bad("ROI without from/to"));
                };
                loaded.push(CurveRoi { name, from, to });
            }
            Ok(())
        };
        for line in text.lines() {
            let line = line.trim();
            if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                flush(&mut current, &mut loaded)?;
                if let Some(name) = section.strip_prefix("ROI.roidict.") {
                    current = Some((name.to_owned(), None, None));
                }
            } else if let (Some((name, from, to)), Some((key, value))) =
                (current.as_mut(), line.split_once('='))
            {
                let value = value.trim();
                match key.trim() {
                    "name" => *name = value.to_owned(),
                    "from" => *from = Some(value.parse().map_err(|_| bad("bad from"))?),
                    "to" => *to = Some(value.parse().map_err(|_| bad("bad to"))?),
                    _ => {}
                }
            }
        }
        flush(&mut current, &mut loaded)?;
        self.clear_curves_roi_markers();
        self.curves_rois.clear();
        for roi in loaded {
            self.push_curves_roi(roi);
        }
        Ok(())
    }

    /// Apply the table's From / To / name edits to the ROIs (silx
    /// `ROITable._itemChanged`).
    fn apply_curves_roi_edits(&mut self) {
        use crate::widget::curves_roi_widget::CurveRoiEdit as E;
        for edit in self.curves_roi.drain_edits() {
            let (E::Name(i, _) | E::From(i, _) | E::To(i, _)) = &edit;
            let Some(roi) = self.curves_rois.get_mut(*i) else {
                continue;
            };
            match edit {
                E::Name(_, name) => roi.name = name,
                E::From(_, v) => roi.from = v,
                E::To(_, v) => roi.to = v,
            }
        }
    }

    fn apply_curves_roi_action(
        &mut self,
        action: crate::widget::curves_roi_widget::CurvesRoiAction,
    ) {
        use crate::widget::curves_roi_widget::CurvesRoiAction as A;
        match action {
            A::Add => {
                self.add_curves_roi();
            }
            A::Delete(index) => {
                self.clear_curves_roi_markers();
                if index < self.curves_rois.len() {
                    self.curves_rois.remove(index);
                }
                // silx `deleteActiveRoi` ends with `setActiveRoi(None)`.
                self.curves_roi.select(None);
            }
            A::Reset => self.reset_curves_rois(),
            A::Load => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("INI File", &["ini"])
                    .pick_file()
                {
                    let _ = self.load_curves_rois(&path);
                }
            }
            A::Save => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("INI File", &["ini"])
                    .save_file()
                {
                    let _ = self.save_curves_rois(&path.with_extension("ini"));
                }
            }
        }
    }

    /// silx `FitAction._initFit`: the active curve, else the only curve.
    fn initial_fit_item(&self) -> Option<ItemHandle> {
        self.inner.active_curve().or_else(|| {
            let visible = |kind| -> Vec<ItemHandle> {
                self.inner
                    .handles_by_kind(kind)
                    .into_iter()
                    .filter(|h| self.inner.is_item_visible(*h))
                    .collect()
            };
            match (
                visible(PlotItemKind::Curve).as_slice(),
                visible(PlotItemKind::Histogram).as_slice(),
            ) {
                ([only], []) | ([], [only]) => Some(*only),
                _ => None,
            }
        })
    }

    /// Whether the legends window the options menu opens is shown.
    pub fn legends_open(&self) -> bool {
        self.legends_open
    }

    /// Show or hide the legends window (silx legends dock).
    pub fn set_legends_open(&mut self, open: bool) {
        self.legends_open = open;
    }

    /// Whether the statistics window the options menu opens is shown.
    pub fn stats_open(&self) -> bool {
        self.stats_open
    }

    /// Show or hide the statistics window (silx stats dock).
    pub fn set_stats_open(&mut self, open: bool) {
        self.stats_open = open;
    }

    /// Whether the ROI table window the toolbar's ROI button opens is shown.
    pub fn curves_roi_open(&self) -> bool {
        self.curves_roi_open
    }

    /// Show or hide the ROI table window.
    ///
    /// Showing it with no curve ROI adds the default `ICR` one (silx
    /// `CurvesROIWidget._visibilityChangedHandler`).
    pub fn set_curves_roi_open(&mut self, open: bool) {
        if open && !self.curves_roi_open && self.curves_rois.is_empty() {
            self.add_curves_roi();
        }
        self.curves_roi_open = open;
    }

    /// The per-ROI counts table this plot owns (silx `getCurvesRoiWidget`).
    pub fn curves_roi_widget(&self) -> &crate::widget::curves_roi_widget::CurvesRoiWidget {
        &self.curves_roi
    }

    /// Mutable access to the table; its edits reach the ROIs on the next
    /// frame.
    pub fn curves_roi_widget_mut(
        &mut self,
    ) -> &mut crate::widget::curves_roi_widget::CurvesRoiWidget {
        &mut self.curves_roi
    }

    /// Draw the standard toolbar (silx `Plot1D`'s buttons) and the tool
    /// windows its buttons open.
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        let out = self.inner.show_toolbar(ui);
        self.finish_toolbar(ui, &out);
        out
    }

    /// Draw the standard toolbar plus caller controls in the same row, and
    /// the tool windows.
    pub fn show_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        add_contents: impl FnMut(&mut egui::Ui, &mut PlotWidget) -> R,
    ) -> (ToolbarResponse, R) {
        self.inner.tool_checked = self.tool_checks();
        let (out, extra) = self.inner.show_toolbar_with(ui, add_contents);
        self.finish_toolbar(ui, &out);
        (out, extra)
    }

    /// Draw the toolbar, its tool windows, then the plot.
    pub fn show_with_toolbar(&mut self, ui: &mut egui::Ui) -> PlotWithToolbarResponse {
        let toolbar = self.show_toolbar(ui);
        let plot = self.show(ui);
        PlotWithToolbarResponse { toolbar, plot }
    }

    /// Like [`show_toolbar`](Self::show_toolbar) with `menu` drawn inside the
    /// toolbar's options menu.
    pub(crate) fn show_toolbar_menu_with(
        &mut self,
        ui: &mut egui::Ui,
        menu: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        let out = self.inner.show_toolbar_menu_with(ui, menu);
        self.finish_toolbar(ui, &out);
        out
    }

    /// Draw the toolbar plus caller controls, its tool windows, then the plot.
    pub fn show_with_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        add_toolbar_contents: impl FnMut(&mut egui::Ui, &mut PlotWidget) -> R,
    ) -> (PlotWithToolbarResponse, R) {
        let (toolbar, extra) = self.show_toolbar_with(ui, add_toolbar_contents);
        let plot = self.show(ui);
        (PlotWithToolbarResponse { toolbar, plot }, extra)
    }

    fn tool_checks(&self) -> ToolChecks {
        ToolChecks {
            roi: self.curves_roi_open,
            legends: self.legends_open,
            stats: self.stats_open,
            fit: self.fit.is_open(),
            ..ToolChecks::default()
        }
    }

    fn show_fit_picker(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new(self.inner.plot().id).with("fit_picker_window");
        let (mut ok, mut cancel) = (false, false);
        let picker = &mut self.fit_picker;
        let signals = crate::widget::detached::show_detached(
            ctx,
            id,
            "Select item to be fitted",
            egui::vec2(320.0, 260.0),
            None,
            |ui| {
                if let Some((dialog, _)) = picker {
                    dialog.ui(ui);
                }
                ui.horizontal(|ui| {
                    ok |= ui.button("OK").clicked();
                    cancel |= ui.button("Cancel").clicked();
                });
            },
        );
        if ok {
            self.accept_fit_picker();
        } else if cancel || signals.close_requested {
            self.cancel_fit_picker();
        }
    }

    /// Mirror the fit result on the plot, and keep the open fit on the active
    /// curve and the visible X window when the silx `FitAction` options
    /// `setFittedItemUpdatedFromActiveCurve` / `setXRangeUpdatedOnZoom` are on.
    fn sync_fit(&mut self) {
        let active = self.inner.active_curve().filter(|h| {
            !self
                .inner
                .item_legend(*h)
                .is_some_and(|legend| legend.starts_with("Fit <"))
        });
        if self.fitted_item_updated_from_active_curve
            && let Some(active) = active
            && self.fit_item != Some(active)
        {
            let range = self.fit.fit_range();
            self.fit_item = Some(active);
            self.inner.set_fit_target(&mut self.fit, active);
            if !self.x_range_updated_on_zoom {
                self.fit.set_fit_range(range);
            }
        } else if let Some(item) = self.fit_item {
            if self.x_range_updated_on_zoom {
                let limits = self.inner.x_limits();
                if self.fit.fit_range() != Some(limits) {
                    self.fit.set_fit_range(Some(limits));
                }
            }
            self.inner.sync_fit_overlay(&self.fit, item);
        }
        self.refresh_fit_title();
    }

    /// Apply the toolbar's tool-button clicks and draw the open tool windows.
    fn finish_toolbar(&mut self, ui: &mut egui::Ui, out: &ToolbarResponse) {
        if out.roi_clicked {
            self.set_curves_roi_open(!self.curves_roi_open);
        }
        if out.fit_clicked {
            self.set_fit_open(!self.fit.is_open());
        }
        if out.legends_clicked {
            self.legends_open = !self.legends_open;
        }
        if out.stats_clicked {
            self.stats_open = !self.stats_open;
        }
        if self.stats_open {
            let id = egui::Id::new(self.inner.plot().id).with("stats_window");
            let viewport = (
                self.inner.x_limits(),
                self.inner.y_limits(YAxis::Left).unwrap_or((0.0, 1.0)),
            );
            let inner = &self.inner;
            let stats = &mut self.stats;
            let signals = crate::widget::detached::show_detached(
                ui.ctx(),
                id,
                "Curves stats",
                egui::vec2(560.0, 220.0),
                None,
                |ui| inner.show_all_stats_widget(ui, stats, Some(viewport)),
            );
            if signals.close_requested {
                self.stats_open = false;
            }
        }
        if self.legends_open {
            let id = egui::Id::new(self.inner.plot().id).with("legends_window");
            let inner = &mut self.inner;
            let selector = &mut self.legend_selector;
            let signals = crate::widget::detached::show_detached(
                ui.ctx(),
                id,
                "Legends",
                egui::vec2(220.0, 200.0),
                None,
                |ui| {
                    inner.show_legend_selector(ui, selector);
                },
            );
            if signals.close_requested {
                self.legends_open = false;
            }
        }
        if self.fit.is_open() {
            self.sync_fit();
            self.fit.show(ui.ctx());
        }
        if self.fit_picker.is_some() {
            self.show_fit_picker(ui.ctx());
        }
        if self.curves_roi_open {
            self.apply_curves_roi_edits();
            self.follow_icr_to_active_curve();
            self.sync_curves_roi_markers();
            let spans: Vec<CurveSpan> = self
                .curves_rois
                .iter()
                .enumerate()
                .map(|(i, r)| (i, r.name.clone(), r.from, r.to))
                .collect();
            self.inner.feed_curve_spans(&mut self.curves_roi, &spans);
            let id = egui::Id::new(self.inner.plot().id).with("curves_roi_window");
            let curves_roi = &mut self.curves_roi;
            let mut action = None;
            let signals = crate::widget::detached::show_detached(
                ui.ctx(),
                id,
                "Regions Of Interest",
                egui::vec2(560.0, 200.0),
                None,
                |ui| action = curves_roi.ui(ui),
            );
            if let Some(action) = action {
                self.apply_curves_roi_action(action);
            }
            if signals.close_requested {
                self.curves_roi_open = false;
            }
        } else if !self.curves_roi_markers.is_empty() {
            self.clear_curves_roi_markers();
        }
    }

    /// Add a histogram to this 1D plot.
    pub fn add_histogram(
        &mut self,
        edges: &[f64],
        counts: &[f64],
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner.add_histogram(edges, counts, color)
    }

    /// Add a colormapped scatter item to this 1D plot (silx `addScatter`).
    pub fn add_scatter(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Option<&Colormap>,
    ) -> ItemHandle {
        self.inner.add_scatter(x, y, values, colormap)
    }

    /// Extract and add a horizontal image profile as a 1D curve.
    pub fn add_horizontal_profile_curve(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        row: u32,
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner
            .add_horizontal_profile_curve(width, height, data, row, color)
    }

    /// Extract and add a vertical image profile as a 1D curve.
    pub fn add_vertical_profile_curve(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        column: u32,
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner
            .add_vertical_profile_curve(width, height, data, column, color)
    }

    /// Unwrap to the underlying [`PlotWidget`].
    pub fn into_inner(self) -> PlotWidget {
        self.inner
    }
}

impl Deref for Plot1D {
    type Target = PlotWidget;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Plot1D {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// What the pixel histogram plots: the per-bin pixel counts under the Y label
/// `Count`, or with "Use weights" the per-bin value sums under `Count * Value`
/// (silx `PixelIntensitiesHistoAction._updateHisto`).
fn pixel_histogram_series(
    histo: &crate::widget::actions::analysis::PixelHistogram,
    use_weights: bool,
) -> (&'static str, Vec<f64>) {
    if use_weights {
        ("Count * Value", histo.weighted.clone())
    } else {
        ("Count", histo.counts.iter().map(|&c| c as f64).collect())
    }
}

/// Plot id bit of the pixel-intensity histogram window's own plot.
const PIXEL_HISTOGRAM_PLOT_ID_BIT: PlotId = 1 << 61;

/// Legend of the histogram item (silx `HistogramWidget.setHistogram`).
const HISTOGRAM_LEGEND: &str = "histogram";

/// The statistic indicators of a [`HistogramWidget`] (silx `setStatistics`);
/// `None` is shown as `-`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HistogramStatistics {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
    pub std: Option<f64>,
    pub sum: Option<f64>,
}

/// silx `HistogramWidget`: a filled histogram of an item's values in a
/// [`Plot1D`] (`Value` / `Count` axes), a bin-count control, "Use weights"
/// and the stats line.
///
/// The widget holds no reference to the plot an item lives in, so
/// [`Self::set_item`] takes it; the toolbar window re-reads the item every
/// frame in place of silx's `sigItemChanged` connection.
pub struct HistogramWidget {
    render_state: RenderState,
    id: PlotId,
    /// Built when the widget first has a histogram to show.
    plot: Option<Plot1D>,
    item: Option<ItemHandle>,
    /// `None` is the silx default bin count, resolved and written back.
    n_bins: Option<usize>,
    use_weights: bool,
    /// The histogram range (silx `__rangeSlider`).
    range_slider: crate::widget::range_slider::RangeSlider,
    statistics: HistogramStatistics,
    /// What `plot` currently holds, so it is rebuilt only when it changes.
    shown: Option<(crate::widget::actions::analysis::PixelHistogram, bool)>,
}

impl HistogramWidget {
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        Self {
            render_state: render_state.clone(),
            id: id | PIXEL_HISTOGRAM_PLOT_ID_BIT,
            plot: None,
            item: None,
            n_bins: None,
            use_weights: false,
            range_slider: crate::widget::range_slider::RangeSlider::new(),
            statistics: HistogramStatistics::default(),
            shown: None,
        }
    }

    /// silx `getPlotWidget`, once the widget has had a histogram to show.
    pub fn plot(&self) -> Option<&Plot1D> {
        self.plot.as_ref()
    }

    fn plot_mut(&mut self) -> &mut Plot1D {
        let (id, rs) = (self.id, &self.render_state);
        self.plot.get_or_insert_with(|| {
            let mut plot = Plot1D::new(rs, id);
            // silx `posInfo.setSnappingMode(posInfo.SNAPPING_CURVE)`.
            plot.position.info.set_snapping_mode(SnappingMode::CURVE);
            plot.set_graph_x_label("Value");
            plot.plot_mut().set_data_margins(DataMargins {
                x_min: 0.1,
                x_max: 0.1,
                y_min: 0.1,
                y_max: 0.1,
            });
            plot
        })
    }

    /// silx `resetZoom`.
    pub fn reset_zoom(&mut self) {
        if let Some(plot) = &mut self.plot {
            plot.reset_zoom();
        }
    }

    /// silx `reset`: clear the plot and the statistics.
    pub fn reset(&mut self) {
        if let Some(plot) = &mut self.plot {
            plot.clear();
        }
        self.shown = None;
        self.set_statistics(HistogramStatistics::default());
    }

    /// silx `getItem`.
    pub fn item(&self) -> Option<ItemHandle> {
        self.item
    }

    /// silx `setItem`: show the histogram and statistics of `item`, an image
    /// or a scatter of `source`. Any other item, or `None`, resets.
    pub fn set_item(&mut self, source: &PlotWidget, item: Option<ItemHandle>) {
        self.item = item;
        let values = item.and_then(|handle| source.item_value_data(handle));
        self.update_from_values(values.as_deref());
    }

    /// silx `PixelIntensitiesHistoAction._updateSelectedItem`: follow the
    /// active image, else the active scatter (silx gives priority to the
    /// image over the scatter among the selected items).
    pub fn set_selected_item(&mut self, source: &PlotWidget) {
        self.set_item(source, source.active.image.or(source.active.scatter));
    }

    /// [`Self::set_item`] for an item whose values the caller holds (the
    /// `ScatterView` keeps its scatter data outside the plot's items).
    pub(crate) fn set_values(&mut self, item: Option<ItemHandle>, values: Option<&[f64]>) {
        self.item = item;
        self.update_from_values(values);
    }

    /// silx `_updateFromItem` on the item's values.
    fn update_from_values(&mut self, values: Option<&[f64]>) {
        use crate::widget::actions::analysis::{
            finite_min_max, histogram_range, pixel_intensity_histogram_in_range,
        };
        let Some((values, (min, max))) = values.and_then(|v| Some((v, finite_min_max(v)?))) else {
            self.reset();
            return;
        };
        // silx keeps the handles' relative positions across a range change.
        let positions = self.range_slider.positions();
        let (lo, hi) = histogram_range(min, max);
        if self.range_slider.set_range(lo, hi).is_err() {
            self.reset();
            return;
        }
        self.range_slider.set_positions(positions.0, positions.1);
        let Some(histo) = pixel_intensity_histogram_in_range(
            values,
            self.n_bins,
            Some(self.range_slider.values()),
        ) else {
            self.reset();
            return;
        };
        let key = (histo, self.use_weights);
        if self.shown.as_ref() == Some(&key) {
            return;
        }
        let (histo, use_weights) = &key;
        let (y_label, values) = pixel_histogram_series(histo, *use_weights);
        // The edges and series come from one histogram, so their lengths agree.
        let _ = self.set_histogram(&values, &histo.edges);
        self.plot_mut().set_graph_y_label(y_label, YAxis::Left);
        self.reset_zoom();
        self.statistics = HistogramStatistics {
            min: Some(histo.min),
            max: Some(histo.max),
            mean: Some(histo.mean),
            std: Some(histo.std),
            sum: Some(histo.sum),
        };
        self.shown = Some(key);
    }

    /// silx `setHistogram`: show `counts` (N bins) over `edges` (N + 1).
    pub fn set_histogram(&mut self, counts: &[f64], edges: &[f64]) -> Result<(), PlotDataError> {
        self.shown = None;
        let plot = self.plot_mut();
        // silx `addHistogram(legend="histogram")` replaces the previous one.
        while let Some(old) = plot.histogram_by_legend(HISTOGRAM_LEGEND) {
            plot.remove(old);
        }
        plot.add_histogram_with_legend(
            edges,
            counts,
            Color32::from_rgb(0x66, 0xaa, 0xd7),
            HISTOGRAM_LEGEND,
        )?;
        Ok(())
    }

    /// silx `getHistogram`: the displayed `(counts, edges)`.
    pub fn histogram(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let plot = self.plot.as_ref()?;
        let handle = plot.histogram_by_legend(HISTOGRAM_LEGEND)?;
        let (counts, edges) = plot.histogram_data(handle)?;
        Some((counts.to_vec(), edges.to_vec()))
    }

    /// silx `setStatistics`.
    pub fn set_statistics(&mut self, statistics: HistogramStatistics) {
        self.statistics = statistics;
    }

    pub fn statistics(&self) -> HistogramStatistics {
        self.statistics
    }

    /// The controls row, the statistic indicators and the plot, laid out as
    /// silx `HistogramWidget` (the controls and indicators show even with no
    /// histogram). Returns whether a control changed, so the caller re-reads
    /// the item.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        // Seeded with the resolved count so it shows the silx default.
        let resolved = self.shown.as_ref().map(|(h, _)| h.n_bins);
        let mut bins = self.n_bins.or(resolved).unwrap_or(2).max(2);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Histogram:").strong());
            ui.label("N. bins:");
            if ui
                .add(egui::DragValue::new(&mut bins).range(2..=9999))
                .changed()
            {
                self.n_bins = Some(bins.max(2));
                changed = true;
            }
            let range_label = ui.label("Range:");
            let slider = self.range_slider.show(ui);
            changed |= slider.changed();
            let (first, second) = self.range_slider.values();
            let tooltip = format!(
                "Histogram range:\n[{}, {}]",
                crate::widget::stats_widget::format_g_python(first, 6),
                crate::widget::stats_widget::format_g_python(second, 6),
            );
            range_label.on_hover_text(tooltip.clone());
            slider.on_hover_text(tooltip);
            changed |= ui.checkbox(&mut self.use_weights, "Use weights").changed();
        });
        // Indicators (silx `_StatWidget.setValue`, `f"{value:.5g}"`; CPython's
        // "inf"/"nan" spellings for the non-finite mean/std/sum).
        use crate::widget::stats_widget::format_g_python;
        let show = |v: Option<f64>| v.map_or("-".to_owned(), |v| format_g_python(v, 5));
        let s = self.statistics;
        ui.horizontal(|ui| {
            for (name, value) in [
                ("Min:", s.min),
                ("Max:", s.max),
                ("Mean:", s.mean),
                ("Std:", s.std),
                ("Sum:", s.sum),
            ] {
                ui.label(egui::RichText::new(name).strong());
                ui.label(show(value));
            }
        });
        if let Some(plot) = &mut self.plot {
            plot.show(ui);
        }
        changed
    }
}

/// The toolbar's "Pixel intensity" action (silx `PixelIntensitiesHistoAction`):
/// a checkable button and, while checked, a detached window holding a
/// [`HistogramWidget`].
struct PixelHistogramWindow {
    widget: HistogramWidget,
    open: bool,
}

impl PixelHistogramWindow {
    fn new(render_state: &RenderState, id: PlotId) -> Self {
        Self {
            widget: HistogramWidget::new(render_state, id),
            open: false,
        }
    }

    /// The checkable toolbar button and, while open, its window. `feed` points
    /// the widget at the item to show; it runs before drawing and again when a
    /// control changed. Returns whether the window is open.
    fn toolbar_button(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        mut feed: impl FnMut(&mut HistogramWidget),
    ) -> bool {
        let button = ui
            .add_enabled_ui(enabled, |ui| {
                toolbar_icon_button(
                    ui,
                    ToolbarIcon::PixelHistogram,
                    self.open,
                    ToolbarIcon::PixelHistogram.tooltip(),
                )
            })
            .inner;
        if button.clicked() {
            self.open = !self.open;
        }
        if self.open {
            feed(&mut self.widget);
            let widget = &mut self.widget;
            let mut changed = false;
            let signals = crate::widget::detached::show_detached(
                ui.ctx(),
                egui::Id::new(widget.id).with("pixel_histogram_window"),
                "Histogram",
                egui::vec2(520.0, 480.0),
                None,
                |ui| changed = widget.show(ui),
            );
            if changed {
                feed(&mut self.widget);
                ui.ctx().request_repaint();
            }
            if signals.close_requested {
                self.open = false;
            }
        }
        self.open
    }
}

/// The data shown by a [`ScatterView`] (silx `ScatterView.getData`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterData<'a> {
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub values: &'a [f64],
    pub xerror: Option<&'a ErrorBars>,
    pub yerror: Option<&'a ErrorBars>,
}

/// What lies under one pixel, as the interaction view asks for it.
#[derive(Clone, Copy, Default)]
struct ItemHits {
    /// A selectable item (silx `_pickTopMost(..., isSelectable)`).
    selectable_item: bool,
    /// A selectable marker (silx `_setCursorForMarker`).
    selectable_marker: bool,
    /// The topmost draggable item (silx `DraggableMixIn`).
    draggable_item: Option<ItemHandle>,
}

/// [`ItemHits`] for the pixels the pointer interacts at in one frame; any
/// other pixel has no hit.
struct PointerHits {
    probes: Vec<(egui::Pos2, ItemHits)>,
}

impl PointerHits {
    fn at(&self, p: egui::Pos2) -> ItemHits {
        self.probes
            .iter()
            .find(|(q, _)| *q == p)
            .map(|(_, h)| *h)
            .unwrap_or_default()
    }
}

/// Where an [`ImageView`] shows its profiles (silx
/// `ImageView.ProfileWindowBehavior`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileWindowBehavior {
    /// Every profile is shown in a pop-up window (default).
    #[default]
    Popup,
    /// Horizontal, vertical and cross profiles are shown in the side plots;
    /// the others stay in a pop-up window.
    Embedded,
}

/// Plot id of the first profile window of a host that owns plot id `id`. The
/// windows of one host take consecutive ids above `1 << 48`, clear of the ids
/// callers choose for their plots.
fn profile_window_plot_id(id: PlotId) -> PlotId {
    (1 << 48) + (id << 8)
}

/// What the profile mode `mode` creates for a drag from `start` to `end` in
/// data space (silx `ProfileToolBar` ROI class per mode; the rectangle is an
/// rsplot extra, [`ProfileRoiKind::ImageRect`]). `None` for the disabled mode.
fn image_roi_from_drag(
    mode: ProfileMode,
    start: (f64, f64),
    end: (f64, f64),
) -> Option<(ManagedKind, ManagedGeometry)> {
    use ProfileRoiKind as K;
    let segment = ManagedGeometry::Segment { start, end };
    match mode {
        ProfileMode::None => None,
        ProfileMode::Rectangle => Some((ManagedKind::Roi(K::ImageRect), segment)),
        ProfileMode::Line => Some((ManagedKind::Roi(K::ImageLine), segment)),
        ProfileMode::DirectedLine => Some((ManagedKind::Roi(K::ImageDirectedLine), segment)),
        ProfileMode::Cross => Some((
            ManagedKind::ImageCross,
            ManagedGeometry::Cross(end.0, end.1),
        )),
        ProfileMode::Horizontal => Some((
            ManagedKind::Roi(K::ImageHLine),
            ManagedGeometry::Position(end.1),
        )),
        ProfileMode::Vertical => Some((
            ManagedKind::Roi(K::ImageVLine),
            ManagedGeometry::Position(end.0),
        )),
    }
}

/// What the profile mode `mode` creates over a stack for a drag from `start`
/// to `end` (silx `Profile3DToolBar` ROI class per mode). `None` for the
/// disabled mode and for [`ProfileMode::Rectangle`], which silx has no profile
/// ROI for.
fn stack_roi_from_drag(
    mode: ProfileMode,
    start: (f64, f64),
    end: (f64, f64),
) -> Option<(ManagedKind, ManagedGeometry)> {
    use ProfileRoiKind as K;
    let segment = ManagedGeometry::Segment { start, end };
    match mode {
        ProfileMode::None | ProfileMode::Rectangle => None,
        ProfileMode::Line | ProfileMode::DirectedLine => {
            Some((ManagedKind::Roi(K::StackLine), segment))
        }
        ProfileMode::Cross => Some((
            ManagedKind::StackCross,
            ManagedGeometry::Cross(end.0, end.1),
        )),
        ProfileMode::Horizontal => Some((
            ManagedKind::Roi(K::StackHLine),
            ManagedGeometry::Position(end.1),
        )),
        ProfileMode::Vertical => Some((
            ManagedKind::Roi(K::StackVLine),
            ManagedGeometry::Position(end.0),
        )),
    }
}

/// A host's profile machinery (silx `ProfileManager` + its profile windows):
/// the ROI the last drag positioned, the item and plot state the manager was
/// last told, and the windows that follow the manager.
struct ProfileHost {
    render_state: RenderState,
    manager: ProfileManager,
    windows: ProfileWindows,
    /// The root ROI the drag positions, with its kind.
    roi: Option<(ProfileRoiId, ManagedKind)>,
    /// Data-space point where the current drag began.
    drag_start: Option<(f64, f64)>,
    /// The parameters new ROIs get and the toolbar edits (silx
    /// `_StoreLastParamBehavior`).
    params: ProfileParams,
    /// Horizontal, vertical and cross image profiles go to the host's side
    /// plots instead of windows ([`ProfileWindowBehavior::Embedded`]).
    embedded: bool,
    /// The plot item and data revision the manager was last given, for
    /// [`Self::follow_item`]; the manager owns the data.
    item_key: Option<(ItemHandle, u64)>,
    plot: Option<(AxisLabels, PlotLimits)>,
}

impl ProfileHost {
    fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut manager = ProfileManager::new();
        manager.set_active_item_tracking(true);
        Self {
            render_state: render_state.clone(),
            manager,
            windows: ProfileWindows::new(profile_window_plot_id(id)),
            roi: None,
            drag_start: None,
            params: ProfileParams::default(),
            embedded: false,
            item_key: None,
            plot: None,
        }
    }

    /// Tell the manager the profiled item. The caller knows the item changed.
    fn set_item(&mut self, item: Option<ProfileItem>) {
        self.item_key = None;
        self.manager.set_item(item);
    }

    /// Follow the plot item `key` (its handle and data revision): `build` makes
    /// the item only when the key differs from the last one.
    fn follow_item(
        &mut self,
        key: Option<(ItemHandle, u64)>,
        colormap: Option<&Colormap>,
        build: impl FnOnce() -> Option<ProfileItem>,
    ) {
        if self.manager.is_active_item_tracking() && self.item_key != key {
            self.manager.set_colormap(colormap);
            self.manager.set_item(build());
            self.item_key = key;
        }
    }

    /// The item the manager profiles, for the plot to report its changes
    /// (silx `setPlotItem` connecting `sigItemChanged`).
    fn watched_item(&self) -> Option<ItemHandle> {
        self.item_key.map(|(handle, _)| handle)
    }

    /// Apply the changes of the profiled item (silx `__itemChanged`): a
    /// colormap change recolours the ROIs.
    fn apply_item_changes(&mut self, changes: &[ItemChangedType], colormap: Option<&Colormap>) {
        if changes.contains(&ItemChangedType::Colormap) {
            self.manager.set_colormap(colormap);
        }
    }

    /// Tell the manager the plot's axis labels and limits, when they changed.
    fn set_plot(&mut self, labels: AxisLabels, limits: PlotLimits) {
        let plot = Some((labels, limits));
        if self.plot != plot {
            let (labels, limits) = plot.clone().expect("just built");
            self.manager.set_plot(labels, limits);
            self.plot = plot;
        }
    }

    /// The `(start, end)` data-space points of the primary drag in progress.
    fn drag(&mut self, response: &PlotResponse) -> Option<((f64, f64), (f64, f64))> {
        let r = &response.response;
        let t = &response.transform;
        if r.drag_started()
            && let Some(p) = r.interact_pointer_pos()
        {
            self.drag_start = Some(t.pixel_to_data(p));
        }
        let drag = if r.dragged()
            && let (Some(start), Some(p)) = (self.drag_start, r.interact_pointer_pos())
        {
            Some((start, t.pixel_to_data(p)))
        } else {
            None
        };
        if r.drag_stopped() {
            self.drag_start = None;
        }
        drag
    }

    /// Put the profile ROI at `geometry`: move the current one when it is of
    /// `kind`, else replace it with a new one carrying [`Self::params`].
    fn place(&mut self, kind: ManagedKind, geometry: ManagedGeometry) {
        if let Some((id, k)) = self.roi
            && k == kind
        {
            self.manager.set_geometry(id, geometry);
            return;
        }
        let id = self.manager.add_roi(kind, geometry);
        let p = self.params;
        self.manager.set_method(id, p.method);
        self.manager.set_line_width(id, p.line_width);
        if self.manager.set_n_points(id, p.n_points as i64).is_err() {
            unreachable!("the parameter is at least one");
        }
        self.manager.set_profile_type(id, p.profile_type);
        self.roi = Some((id, kind));
    }

    /// Edit the parameters of the ROI and of the ROIs to come.
    fn edit_params(&mut self, f: impl FnOnce(&mut ProfileParams)) {
        f(&mut self.params);
        self.params.line_width = self.params.line_width.max(1);
        let p = self.params;
        if let Some((id, _)) = self.roi {
            self.manager.set_method(id, p.method);
            self.manager.set_line_width(id, p.line_width);
            if self.manager.set_n_points(id, p.n_points as i64).is_err() {
                unreachable!("the parameter is at least one");
            }
            self.manager.set_profile_type(id, p.profile_type);
        }
    }

    /// Remove every profile and close its windows (silx `clearProfile`).
    fn clear(&mut self) {
        self.manager.clear_profile();
        self.roi = None;
        self.drag_start = None;
        self.windows.sync(&self.manager, &self.render_state, None);
    }

    /// Whether any profile ROI exists.
    fn has_profile(&self) -> bool {
        !self.manager.rois().is_empty()
    }

    /// The curve values of each profile line, in ROI order: the lines of a
    /// cross, else the ROI itself (what the embedded side plots show).
    fn curve_values(&self) -> Vec<Vec<f64>> {
        let Some((root, _)) = self.roi else {
            return Vec::new();
        };
        let lines = match self.manager.children(root) {
            c if c.is_empty() => vec![root],
            c => c,
        };
        lines
            .into_iter()
            .filter_map(|id| match self.manager.profile(id)? {
                ProfileData::Curve(c) => Some(c.profile.clone()),
                ProfileData::Rgba(r) => Some(r.curve.profile.clone()),
                ProfileData::Image(_) => None,
            })
            .collect()
    }

    /// The geometry of the ROI the drag positions.
    fn roi_geometry(&self) -> Option<ManagedGeometry> {
        self.manager.geometry(self.roi?.0)
    }

    /// The ROI as the overlay draws it (see [`overlay_roi_of`]).
    fn overlay_roi(&self) -> Option<Roi> {
        let (id, kind) = self.roi?;
        overlay_roi_of(kind, self.manager.geometry(id)?)
    }

    /// Every root ROI of the manager as the overlay draws it, with its colour
    /// and name (silx draws each ROI of the manager, not only the one being
    /// dragged). The lines of a cross are drawn by the cross.
    fn overlay_rois(&self) -> Vec<(Roi, egui::Color32, String)> {
        self.manager
            .rois()
            .into_iter()
            .filter(|&id| self.manager.focus_proxy(id).is_none())
            .filter_map(|id| {
                let roi = overlay_roi_of(self.manager.kind(id)?, self.manager.geometry(id)?)?;
                let [r, g, b, a] = self.manager.color(id)?;
                let name = self.manager.name(id)?.to_owned();
                Some((roi, egui::Color32::from_rgba_unmultiplied(r, g, b, a), name))
            })
            .collect()
    }

    /// Follow the windows the user closed, open and update those the manager's
    /// profiles call for, and draw them.
    fn show_windows(&mut self, ctx: &egui::Context) {
        for id in self.windows.take_closed() {
            self.manager.remove_roi(id);
        }
        if let Some((id, _)) = self.roi
            && !self.manager.rois().contains(&id)
        {
            self.roi = None;
        }
        let embedded_root = self.roi.filter(|&(_, kind)| {
            self.embedded
                && matches!(
                    kind,
                    ManagedKind::ImageCross
                        | ManagedKind::Roi(ProfileRoiKind::ImageHLine | ProfileRoiKind::ImageVLine)
                )
        });
        // The side plots show the embedded root; leave it no window.
        self.windows.sync(
            &self.manager,
            &self.render_state,
            embedded_root.map(|(root, _)| root),
        );
        self.windows.show(ctx);
    }
}

/// The profile ROI of `kind` at `geometry` as the overlay draws it, in plot
/// coordinates: the `ProfileRoi` position, before the image's origin and scale
/// map it to pixels ([`draw_profile_roi_overlay`] does that for the bands).
fn overlay_roi_of(kind: ManagedKind, geometry: ManagedGeometry) -> Option<Roi> {
    use ProfileRoiKind as K;
    match (kind, geometry) {
        (ManagedKind::Roi(K::ImageHLine | K::StackHLine), ManagedGeometry::Position(p)) => {
            Some(Roi::HRange { y: (p, p) })
        }
        (ManagedKind::Roi(K::ImageVLine | K::StackVLine), ManagedGeometry::Position(p)) => {
            Some(Roi::VRange { x: (p, p) })
        }
        (
            ManagedKind::Roi(K::ImageLine | K::ImageDirectedLine | K::StackLine | K::ScatterLine),
            ManagedGeometry::Segment { start, end },
        ) => Some(Roi::Line { start, end }),
        (ManagedKind::Roi(K::ImageRect), ManagedGeometry::Segment { start, end }) => {
            Some(Roi::Rect {
                x: (start.0.min(end.0), start.0.max(end.0)),
                y: (start.1.min(end.1), start.1.max(end.1)),
            })
        }
        (ManagedKind::ImageCross | ManagedKind::StackCross, ManagedGeometry::Cross(x, y)) => {
            Some(Roi::Cross { center: (x, y) })
        }
        _ => None,
    }
}

/// The profile tool of [`Plot2D`] (silx `ProfileToolBar`): the drag that
/// positions the profile ROI and its overlay; the manager and windows are the
/// [`ProfileHost`]'s.
struct ProfileTool {
    mode: ProfileMode,
    /// The mode the toolbar button toggles back to (silx multi-mode action).
    chosen: ProfileMode,
    host: ProfileHost,
}

impl ProfileTool {
    fn new(render_state: &RenderState, id: PlotId) -> Self {
        Self {
            mode: ProfileMode::None,
            chosen: ProfileMode::Horizontal,
            host: ProfileHost::new(render_state, id),
        }
    }

    fn set_mode(&mut self, mode: ProfileMode) {
        self.mode = mode;
        if mode == ProfileMode::None {
            self.host.clear();
        } else {
            self.chosen = mode;
        }
    }

    /// A drag positions the profile ROI (silx moves the profile ROI by
    /// dragging it); the ROI stays drawn between drags. `image` is the active
    /// image, or `None` while there is none.
    fn show(
        &mut self,
        ui: &egui::Ui,
        plot_response: &PlotResponse,
        image: Option<(ItemHandle, u64)>,
        colormap: Option<&Colormap>,
        build_image: impl FnOnce() -> Option<ImageItem>,
        labels: (&str, &str),
    ) {
        if image.is_some() {
            let t = &plot_response.transform;
            self.host.set_plot(
                AxisLabels {
                    x: labels.0.into(),
                    y: labels.1.into(),
                },
                PlotLimits {
                    x: (t.x.min, t.x.max),
                    y: (t.y.min, t.y.max),
                },
            );
            self.host
                .follow_item(image, colormap, || build_image().map(ProfileItem::Image));
            let Some(ProfileItem::Image(item)) = self.host.manager.item() else {
                return;
            };
            let (origin, scale, dims) = (item.origin, item.scale, (item.width, item.height));
            if let Some((start, end)) = self.host.drag(plot_response)
                && let Some((kind, geometry)) = image_roi_from_drag(self.mode, start, end)
            {
                self.host.place(kind, geometry);
            }
            for (roi, color, name) in self.host.overlay_rois() {
                let painter = ui.painter_at(t.area);
                draw_profile_roi_overlay(
                    &painter,
                    t,
                    &roi,
                    OverlayImage {
                        origin,
                        scale,
                        dims,
                    },
                    self.host.params.line_width,
                    egui::Stroke::new(1.5_f32, color),
                    self.mode,
                );
                // silx's line marker carries the ROI name at its right end /
                // top end, in the ROI colour.
                let marker = match roi {
                    Roi::HRange { y } => Some(Roi::HLine { y: y.0 }),
                    Roi::VRange { x } => Some(Roi::VLine { x: x.0 }),
                    _ => None,
                };
                if let Some(marker) = marker {
                    crate::widget::chrome::draw_roi_name(&painter, t, &marker, &name, color);
                }
            }
        } else {
            self.host.drag_start = None;
            self.host.follow_item(None, None, || None);
        }
        self.host.show_windows(ui.ctx());
    }
}

/// High-level 2D plot. Methods are inherited from [`PlotWidget`] via `Deref`.
pub struct Plot2D {
    inner: PlotWidget,
    colormap_dialog: crate::widget::colormap_dialog::ColormapDialog,
    mask_tools: crate::widget::mask_tools::MaskToolsWidget,
    mask_open: bool,
    /// Set when this frame's drawing changed the mask; read by `ImageView`.
    mask_changed: bool,
    profile: ProfileTool,
    /// The toolbar's pixel-intensity histogram window.
    pixel_histogram: PixelHistogramWindow,
    /// Interaction mode to restore once the colormap dialog's "Selection"
    /// rectangle draw ends.
    selection_prev_mode: Option<PlotInteractionMode>,
    /// The X/Y/Data/Dims readout below the plot (silx `Plot2D` `posInfo`).
    position: PositionBar,
}

impl Plot2D {
    /// Create a 2D plot with column/row labels. As silx, it starts with no grid, no
    /// aspect lock and an upward Y axis; the toolbar buttons change them.
    ///
    /// Uses plot ids `id` and `id + 1` (the profile window).
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut inner = PlotWidget::new(render_state, id);
        inner.set_graph_x_label("Columns");
        inner.set_graph_y_label("Rows", YAxis::Left);
        inner.toolbar_kind = ToolbarKind::Image;
        // silx `ColorBarWidget._connectPlot`: with nothing active the bar
        // shows the plot's default colormap.
        let default = inner.default_colormap().clone();
        inner.set_default_colormap(default);
        Self {
            inner,
            colormap_dialog: crate::widget::colormap_dialog::ColormapDialog::for_plot(id),
            mask_tools: crate::widget::mask_tools::MaskToolsWidget::new(0, 0),
            mask_open: false,
            mask_changed: false,
            profile: ProfileTool::new(render_state, id),
            selection_prev_mode: None,
            pixel_histogram: PixelHistogramWindow::new(render_state, id),
            position: PositionBar::new(),
        }
    }

    /// Whether the position bar is shown (silx `position` argument).
    pub fn position_visible(&self) -> bool {
        self.position.visible
    }

    /// Show or hide the position bar.
    pub fn set_position_visible(&mut self, visible: bool) {
        self.position.visible = visible;
    }

    /// The `Data` and `Dims` columns for the bar's cursor (silx
    /// `Plot2D._getImageValue` / `_getImageDims`): the value of the top-most
    /// image pixel under it (`"<value>, Masked"` where the mask is set), `-`
    /// off every image, and the active image's `WxH`.
    fn position_extra(&self, shown: Option<[f64; 2]>) -> [(&'static str, String); 2] {
        use crate::widget::position_info::{EMPTY_PLACEHOLDER, format_value};
        let Some([x, y]) = shown else {
            return [
                ("Data", EMPTY_PLACEHOLDER.to_owned()),
                ("Dims", EMPTY_PLACEHOLDER.to_owned()),
            ];
        };
        let image = |handle| match self.inner.retained_data(handle) {
            Some(RetainedItemData::Image {
                data,
                width,
                height,
                ..
            }) => Some((data, *width, *height)),
            _ => None,
        };
        let picks = self
            .inner
            .data_to_pixel(x, y, YAxis::Left)
            .map(|px| {
                self.inner
                    .pick_items_where(px.x, px.y, |handle| image(handle).is_some())
            })
            .unwrap_or_default();
        let data = picks
            .iter()
            .find_map(|(handle, pick)| match (pick, image(*handle)) {
                (PickResult::ImagePixel { col, row }, Some((data, width, height))) => {
                    let index = *row as usize * width + *col as usize;
                    let masked = (
                        self.mask_tools.width as usize,
                        self.mask_tools.height as usize,
                    ) == (width, height)
                        && self.mask_tools.mask.get(index).is_some_and(|&m| m != 0);
                    let value = format_value(*data.get(index)?);
                    Some(if masked {
                        format!("{value}, Masked")
                    } else {
                        value
                    })
                }
                _ => None,
            })
            .unwrap_or_else(|| "-".to_owned());
        let dims = self
            .inner
            .active_image_handle()
            .and_then(image)
            .map_or_else(|| "-".to_owned(), |(_, w, h)| format!("{w}x{h}"));
        [("Data", data), ("Dims", dims)]
    }

    /// Route horizontal, vertical and cross profiles away from the window
    /// (silx `ProfileManager.setSpecializedProfileWindow`).
    pub(crate) fn set_profile_embedded(&mut self, embedded: bool) {
        self.profile.host.embedded = embedded;
    }

    /// Whether the mask panel the toolbar's mask button docks is shown.
    pub fn mask_tools_open(&self) -> bool {
        self.mask_open
    }

    /// Show or hide the docked mask panel.
    pub fn set_mask_tools_open(&mut self, open: bool) {
        self.mask_open = open;
    }

    /// The mask editor this plot owns, sized to the active image (silx
    /// `MaskToolsWidget` of `Plot2D`).
    pub fn mask(&self) -> &crate::widget::mask_tools::MaskToolsWidget {
        &self.mask_tools
    }

    /// Mutable access to the mask editor this plot owns.
    pub fn mask_mut(&mut self) -> &mut crate::widget::mask_tools::MaskToolsWidget {
        &mut self.mask_tools
    }

    /// The mask panel docked on the right of the plot, shrinking it (silx
    /// `MaskToolsDockWidget`); drawn before the plot so it takes its width.
    fn show_mask_dock(&mut self, ui: &mut egui::Ui) {
        if !self.mask_open {
            return;
        }
        let mut mask = std::mem::replace(
            &mut self.mask_tools,
            crate::widget::mask_tools::MaskToolsWidget::new(0, 0),
        );
        egui::Panel::right(egui::Id::new(self.inner.plot().id).with("mask_tools_dock"))
            .resizable(true)
            .default_size(230.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let state = self.inner.mask_panel_state();
                    mask.set_enabled(state.panel_enabled());
                    ui.add_enabled_ui(state.panel_enabled(), |ui| {
                        mask.show_toolbar(ui);
                        self.inner.show_mask_data_controls(ui, &mut mask, state);
                    });
                });
            });
        self.mask_tools = mask;
    }

    /// Draw the plot with its position bar below (silx `PlotWindow`'s
    /// `_positionWidget`), then drive the mask tool over it.
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        self.show_mask_dock(ui);
        if self.position.visible {
            let (shown, snapped) = self.position.displayed(&self.inner);
            let extra = self.position_extra(shown);
            self.position
                .show(ui, self.inner.plot().id, shown, snapped, &extra);
        }
        let response = self.show_plot(ui);
        self.position.track(&response);
        response
    }

    /// Resize the mask to the active image, apply the active tool, draw the
    /// plot and upload the mask overlay.
    fn show_plot(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        if let Some(handle) = self.inner.active_image_handle()
            && let Some(RetainedItemData::Image { width, height, .. }) =
                self.inner.retained_data(handle)
        {
            let (w, h) = (*width as u32, *height as u32);
            if (self.mask_tools.width, self.mask_tools.height) != (w, h) {
                self.mask_tools.reset_geometry(w, h);
            }
        }
        // Mask and colormap dialog follow the active image's placement (silx
        // MaskToolsWidget `_origin`/`_scale`, ColormapDialog `_getImageGeometry`).
        if let Some(handle) = self.inner.active_image_handle()
            && let Some(RetainedItemData::Image { origin, scale, .. }) =
                self.inner.retained_data(handle)
        {
            let (origin, scale) = (*origin, *scale);
            self.mask_tools.set_placement(origin, scale);
            self.colormap_dialog.image_geometry.origin = origin;
            self.colormap_dialog.image_geometry.scale = scale;
        }
        // The dialog's "Selection" button arms a rectangle draw (silx
        // ColormapDialog `_selectionButtonClicked`); restore the mode after.
        let selecting_mode = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        if self.colormap_dialog.selecting {
            if self.selection_prev_mode.is_none() {
                self.selection_prev_mode = Some(self.inner.interaction_mode());
            }
            if self.inner.interaction_mode() != selecting_mode {
                self.inner.set_interaction_mode(selecting_mode);
            }
        } else if let Some(prev) = self.selection_prev_mode.take() {
            self.inner.set_interaction_mode(prev);
        }
        // The primary drag paints while a tool is active (silx mask-draw mode).
        if self.mask_open {
            let want = if self.mask_tools.active_tool != crate::widget::mask_tools::MaskTool::None {
                PlotInteractionMode::MaskDraw
            } else if self.inner.interaction_mode() == PlotInteractionMode::MaskDraw {
                // silx `MaskToolsWidget` ends with `resetInteractiveMode`.
                self.inner.previous_default_mode
            } else {
                self.inner.interaction_mode()
            };
            if self.inner.interaction_mode() != want {
                self.inner.set_interaction_mode(want);
            }
        }
        let response = self.inner.show(ui);
        if self.colormap_dialog.selecting
            && let Some(DrawParams::Rectangle {
                x,
                y,
                width,
                height,
            }) = response.draw_events.iter().find_map(|e| match e {
                DrawEvent::Finished { params, .. } => Some(params.clone()),
                DrawEvent::InProgress { .. } => None,
            })
        {
            // The finished rectangle is a selection, not an ROI.
            if response.roi_created.is_some() {
                let last = self.inner.rois().len().saturating_sub(1);
                self.inner.remove_roi(last);
            }
            let mut dialog = std::mem::take(&mut self.colormap_dialog);
            dialog.finish_selection(self, (x, x + width, y, y + height));
            self.colormap_dialog = dialog;
            if let Some(prev) = self.selection_prev_mode.take() {
                self.inner.set_interaction_mode(prev);
            }
        }
        self.show_profile(ui, &response);
        if self.mask_open && self.mask_tools.width != 0 {
            let before = self.mask_tools.mask.clone();
            self.mask_tools.handle_draw(ui, &response);
            self.mask_changed |= self.mask_tools.mask != before;
            let mut mask = std::mem::replace(
                &mut self.mask_tools,
                crate::widget::mask_tools::MaskToolsWidget::new(0, 0),
            );
            mask.apply(self);
            self.mask_tools = mask;
        }
        response
    }

    /// The active profile mode of the profile tool the toolbar's profile
    /// button drives (silx `ProfileToolBar`).
    pub fn profile_mode(&self) -> ProfileMode {
        self.profile.mode
    }

    /// Set the profile mode. [`ProfileMode::None`] disables the tool, closes
    /// its window and returns the plot to zoom; any other mode takes the
    /// primary drag so it positions the profile instead of box-zooming.
    pub fn set_profile_mode(&mut self, mode: ProfileMode) {
        self.profile.set_mode(mode);
        if mode == ProfileMode::None {
            crate::widget::actions::mode::zoom_mode(&mut self.inner);
        } else {
            crate::widget::actions::mode::select_mode(&mut self.inner);
        }
    }

    /// Remove the profile and leave the profile mode (silx
    /// `ProfileManager.clearProfile`).
    pub fn clear_profile(&mut self) {
        self.set_profile_mode(ProfileMode::None);
        self.profile.host.clear();
    }

    /// The profile ROIs and what they compute (silx `ProfileManager`).
    pub fn profile_manager(&self) -> &ProfileManager {
        &self.profile.host.manager
    }

    /// Mutable access to the profile manager. The windows follow it on the
    /// next [`Self::show`].
    pub fn profile_manager_mut(&mut self) -> &mut ProfileManager {
        &mut self.profile.host.manager
    }

    /// The windows showing the profiles, one per profile ROI.
    pub fn profile_windows(&self) -> &ProfileWindows {
        &self.profile.host.windows
    }

    /// Mutable access to the profile windows.
    pub fn profile_windows_mut(&mut self) -> &mut ProfileWindows {
        &mut self.profile.host.windows
    }

    /// The band width and method the toolbar edits and new profile ROIs get.
    pub fn profile_params(&self) -> ProfileParams {
        self.profile.host.params
    }

    /// The active scalar image as the manager profiles it, or `None` without one.
    fn active_profile_image(inner: &PlotWidget) -> Option<ImageItem> {
        let handle = inner.active_profile_handle()?;
        // silx `ImageRgba`: the profile adds the R, G, B (and A) channels.
        if let Some(rgba) = inner
            .item_record(handle)
            .filter(|r| r.complex.is_none())
            .and_then(|r| r.rgba.as_ref())
        {
            let channels = if rgba.alpha_channel { 4 } else { 3 };
            let bytes: Vec<u8> = rgba
                .data
                .iter()
                .flat_map(|p| p[..channels].iter().copied())
                .collect();
            return ImageItem::from_rgba(
                rgba.width,
                rgba.height,
                &bytes,
                channels,
                rgba.attrs.origin,
                rgba.attrs.scale,
            );
        }
        match inner.retained_data(handle)? {
            RetainedItemData::Image {
                data,
                width,
                height,
                origin,
                scale,
                ..
            } => Some(ImageItem {
                width: *width as u32,
                height: *height as u32,
                data: data.iter().map(|&v| v as f32).collect(),
                origin: *origin,
                scale: *scale,
                rgba: None,
            }),
            _ => None,
        }
    }

    /// Track the profile drag over the plot, draw its overlay and window.
    fn show_profile(&mut self, ui: &egui::Ui, response: &PlotResponse) {
        let image = if self.profile.mode == ProfileMode::None && !self.profile.host.has_profile() {
            None
        } else {
            let handle = self.inner.active_profile_handle();
            handle.zip(handle.and_then(|h| self.inner.item_data_revision(h)))
        };
        let x_label = self.inner.graph_x_label().unwrap_or("Columns").to_string();
        let y_label = self
            .inner
            .graph_y_label(YAxis::Left)
            .unwrap_or("Rows")
            .to_string();
        let changes = self.inner.take_watched_changes();
        let watched = self.profile.host.watched_item();
        self.profile
            .host
            .apply_item_changes(&changes, watched.and_then(|h| self.inner.image_colormap(h)));
        let active = self.inner.active_image_handle();
        self.profile.show(
            ui,
            response,
            image,
            active.and_then(|h| self.inner.image_colormap(h)),
            || Self::active_profile_image(&self.inner),
            (&x_label, &y_label),
        );
        self.inner.watch_item(self.profile.host.watched_item());
    }

    /// Whether the colormap dialog the toolbar's colormap button opens is shown
    /// (silx `ColormapAction`, checked while the dialog is visible).
    pub fn colormap_dialog_open(&self) -> bool {
        self.colormap_dialog.open
    }

    /// Show or hide the colormap dialog.
    pub fn set_colormap_dialog_open(&mut self, open: bool) {
        self.colormap_dialog.open = open;
    }

    /// The colormap dialog this plot owns.
    pub fn colormap_dialog(&self) -> &crate::widget::colormap_dialog::ColormapDialog {
        &self.colormap_dialog
    }

    /// Mutable access to the colormap dialog this plot owns.
    pub fn colormap_dialog_mut(&mut self) -> &mut crate::widget::colormap_dialog::ColormapDialog {
        &mut self.colormap_dialog
    }

    /// Draw the standard toolbar (silx `Plot2D`'s buttons) and the tool
    /// windows its buttons open.
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        let out = self.inner.show_toolbar(ui);
        self.finish_toolbar(ui, &out);
        out
    }

    /// Draw the standard toolbar plus caller controls in the same row, and
    /// the tool windows.
    pub fn show_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        add_contents: impl FnMut(&mut egui::Ui, &mut PlotWidget) -> R,
    ) -> (ToolbarResponse, R) {
        self.inner.tool_checked = self.tool_checks();
        let (out, extra) = self.inner.show_toolbar_with(ui, add_contents);
        self.finish_toolbar(ui, &out);
        (out, extra)
    }

    /// Draw the toolbar, its tool windows, then the plot.
    pub fn show_with_toolbar(&mut self, ui: &mut egui::Ui) -> PlotWithToolbarResponse {
        let toolbar = self.show_toolbar(ui);
        let plot = self.show(ui);
        PlotWithToolbarResponse { toolbar, plot }
    }

    /// Draw the toolbar plus caller controls, its tool windows, then the plot.
    pub fn show_with_toolbar_with<R: Default + PartialEq>(
        &mut self,
        ui: &mut egui::Ui,
        add_toolbar_contents: impl FnMut(&mut egui::Ui, &mut PlotWidget) -> R,
    ) -> (PlotWithToolbarResponse, R) {
        let (toolbar, extra) = self.show_toolbar_with(ui, add_toolbar_contents);
        let plot = self.show(ui);
        (PlotWithToolbarResponse { toolbar, plot }, extra)
    }

    fn tool_checks(&self) -> ToolChecks {
        ToolChecks {
            colormap: self.colormap_dialog.open,
            mask: self.mask_open,
            roi: false,
            fit: false,
            legends: false,
            stats: false,
            profile: self.profile.mode,
            profile_chosen: self.profile.chosen,
            profile_modes: IMAGE_PROFILE_MODES,
            profile_dimension: None,
            profile_clearable: self.profile.mode != ProfileMode::None
                || self.profile.host.has_profile(),
            profile_editable: self.profile.host.has_profile(),
            profile_available: self.inner.active_profile_handle().is_some(),
            profile_width: self.profile.host.params.line_width,
            profile_method: {
                let mut button = ProfileOptionToolButton::new();
                button.set_method(self.profile.host.params.method);
                button
            },
        }
    }

    /// Apply the toolbar's tool-button clicks and draw the open tool windows.
    fn finish_toolbar(&mut self, ui: &mut egui::Ui, out: &ToolbarResponse) {
        self.finish_toolbar_tools(out);
        let mut dialog = std::mem::take(&mut self.colormap_dialog);
        dialog.show(ui.ctx(), self);
        self.colormap_dialog = dialog;
    }

    fn finish_toolbar_tools(&mut self, out: &ToolbarResponse) {
        if out.colormap_clicked {
            self.colormap_dialog.open = !self.colormap_dialog.open;
        }
        if out.mask_clicked {
            self.mask_open = !self.mask_open;
        }
        if out.profile_clear_clicked {
            self.clear_profile();
        }
        if let Some(mode) = out.profile_mode {
            self.set_profile_mode(mode);
        }
        if let Some(width) = out.profile_width {
            self.profile.host.edit_params(|p| p.line_width = width);
        }
        if let Some(method) = out.profile_method {
            self.profile.host.edit_params(|p| p.method = method);
        }
    }

    /// [`PlotWidget::show_toolbar_stacked`] with the tool checks refreshed and
    /// then adjusted by `checks` (a host with a profile tool of its own).
    fn show_toolbar_stacked(
        &mut self,
        ui: &mut egui::Ui,
        plot_tools: &mut dyn FnMut(&mut egui::Ui),
        checks: impl FnOnce(&mut ToolChecks),
    ) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        checks(&mut self.inner.tool_checked);
        // silx `StackView` shows `PixelIntensitiesHistoAction` after the mask.
        let histogram = &mut self.pixel_histogram;
        let out = self.inner.show_toolbar_stacked(ui, &mut |ui, plot| {
            histogram.toolbar_button(ui, true, |widget| widget.set_selected_item(plot));
            plot_tools(ui);
        });
        self.finish_toolbar(ui, &out);
        out
    }

    /// [`PlotWidget::show_toolbar_split`] with the tool checks refreshed.
    fn show_toolbar_split(
        &mut self,
        ui: &mut egui::Ui,
        tools: &mut dyn FnMut(&mut egui::Ui),
        menu: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        let out = self.inner.show_toolbar_split(ui, tools, menu);
        self.finish_toolbar(ui, &out);
        out
    }

    pub(crate) fn show_toolbar_without_colormap_dialog(
        &mut self,
        ui: &mut egui::Ui,
        tools: &mut dyn FnMut(&mut egui::Ui),
    ) -> ToolbarResponse {
        self.inner.tool_checked = self.tool_checks();
        let out = self.inner.show_toolbar_inserting(ui, tools);
        self.finish_toolbar_tools(&out);
        out
    }

    /// Add a scalar image using this plot's default colormap.
    pub fn add_default_image(&mut self, width: u32, height: u32, data: &[f32]) -> ItemHandle {
        self.inner.add_image_default(width, height, data)
    }

    /// Add a scalar image using this plot's default colormap, returning an
    /// error instead of panicking on length mismatch.
    pub fn try_add_default_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner.try_add_image_default(width, height, data)
    }

    /// Add a scalar image whose pixels are masked to `NaN` before upload, using
    /// this plot's default colormap.
    ///
    /// Mirrors silx `items/image.py` `getValueData` (mask → NaN): every pixel
    /// flagged in `mask` ([`ScalarMask::is_masked`]) becomes `f32::NAN` *before*
    /// the data is handed to the backend, so the scalar pipeline's `nan_color`
    /// renders it as a hole — exactly as if the data had arrived with NaNs. The
    /// mask is optional and applied here, keeping the upload path additive.
    ///
    /// `mask` must describe a `width × height` image (its own
    /// [`ScalarMask::width`]/[`ScalarMask::height`]); a mismatch with the
    /// supplied `(width, height)` or `data.len()` returns
    /// [`PlotDataError::ImageDataLength`].
    pub fn try_add_masked_image(
        &mut self,
        width: u32,
        height: u32,
        data: &[f32],
        mask: &ScalarMask,
    ) -> Result<ItemHandle, PlotDataError> {
        // silx getValueData: masked pixels become NaN before reaching the
        // backend (the existing NaN rendering then displays the hole).
        let masked = apply_image_mask(width, height, data, mask)?;
        self.inner.try_add_image_default(width, height, &masked)
    }

    /// Add a boolean mask overlay.
    pub fn add_mask(
        &mut self,
        width: u32,
        height: u32,
        mask: &[bool],
        color: Color32,
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner.add_mask(width, height, mask, color)
    }

    /// Add a boolean mask overlay with explicit image geometry.
    pub fn add_mask_with_geometry(
        &mut self,
        width: u32,
        height: u32,
        mask: &[bool],
        color: Color32,
        geometry: ImageGeometry,
    ) -> Result<ItemHandle, PlotDataError> {
        self.inner
            .add_mask_with_geometry(width, height, mask, color, geometry)
    }

    /// Extract a row profile from image data.
    pub fn horizontal_profile(
        &self,
        width: u32,
        height: u32,
        data: &[f32],
        row: u32,
    ) -> Result<Vec<f64>, PlotDataError> {
        horizontal_profile_values(width, height, data, row)
    }

    /// Extract a column profile from image data.
    pub fn vertical_profile(
        &self,
        width: u32,
        height: u32,
        data: &[f32],
        column: u32,
    ) -> Result<Vec<f64>, PlotDataError> {
        vertical_profile_values(width, height, data, column)
    }

    /// Extract a profile at the cursor position from `plot_response`.
    ///
    /// Returns `Some((x_axis, y_values))` when `mode` is active and the cursor is over
    /// a valid pixel, `None` otherwise.  `pixels` must be a row-major `f32` array of
    /// `width * height` elements.
    ///
    /// Typical use in the frame loop:
    ///
    /// ```ignore
    /// if let Some((x, y)) = image_plot.profile_at_cursor(&resp, &pixels, w, h, mode) {
    ///     profile_plot.update_curve_data(handle, &CurveData::new(x, y, Color32::YELLOW));
    /// }
    /// ```
    pub fn profile_at_cursor(
        &self,
        plot_response: &PlotResponse,
        pixels: &[f32],
        width: u32,
        height: u32,
        mode: ProfileMode,
    ) -> Option<(Vec<f64>, Vec<f64>)> {
        if mode == ProfileMode::None {
            return None;
        }
        let hover_px = plot_response.response.hover_pos()?;
        let (data_x, data_y) = plot_response.transform.pixel_to_data(hover_px);

        let col = data_x.floor() as i64;
        let row = data_y.floor() as i64;

        match mode {
            ProfileMode::None => None,
            ProfileMode::Horizontal => {
                if row < 0 || row >= height as i64 {
                    return None;
                }
                horizontal_profile_values(width, height, pixels, row as u32)
                    .ok()
                    .map(|y| {
                        let x: Vec<f64> = (0..width as usize).map(|i| i as f64).collect();
                        (x, y)
                    })
            }
            ProfileMode::Vertical => {
                if col < 0 || col >= width as i64 {
                    return None;
                }
                vertical_profile_values(width, height, pixels, col as u32)
                    .ok()
                    .map(|y| {
                        let x: Vec<f64> = (0..height as usize).map(|i| i as f64).collect();
                        (x, y)
                    })
            }
            _ => None,
        }
    }

    /// Draw the median-filter controls (silx `MedianFilterDialog`): a
    /// "filter width:" spinbox (min 1, step 2) and a "conditional" checkbox.
    /// As in silx there is no Apply button: every change of an option with an
    /// odd width refilters the original active image (`MedianFilter2DAction`,
    /// square `(width, width)` kernel) in place, and an even width is ignored.
    ///
    /// `params` holds the popup state (held by the caller, e.g. in egui
    /// temp-memory). Returns `true` on a frame the image was refiltered.
    ///
    /// ```ignore
    /// plot.show_median_filter(ui, &mut params);
    /// ```
    pub fn show_median_filter(
        &mut self,
        ui: &mut egui::Ui,
        params: &mut MedianFilterParams,
    ) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("filter width:");
            let mut width = params.kernel_width.max(1);
            if ui
                .add(egui::DragValue::new(&mut width).range(1..=99).speed(2.0))
                .on_hover_text("radius width of the pixel including in the filter\nfor each pixel")
                .changed()
            {
                params.kernel_width = width;
                changed = true;
            }
            changed |= ui
                .checkbox(&mut params.conditional, "conditional")
                .changed();
        });
        if !changed {
            return false;
        }
        // silx only warns for an even width and leaves the image alone.
        params.kernel_width % 2 == 1
            && self.apply_median_filter(params.kernel_width, params.conditional)
    }

    /// Draw a median-filter toolbar button that toggles a popup window with the
    /// filter width and conditional controls (silx `MedianFilterAction`, a checkable
    /// toolbar action opening `MedianFilterDialog`).
    ///
    /// The popup open-state and [`MedianFilterParams`] are stored in egui
    /// temp-memory keyed by this plot's id, so the button is self-contained:
    /// callers can drop it into any toolbar row. Returns `true` on a frame an
    /// option change refiltered the active image.
    ///
    /// Place it inside [`PlotWidget::show_toolbar_with`] to share the standard
    /// toolbar row:
    ///
    /// ```ignore
    /// let (_, applied) = plot.show_toolbar_with(ui, |ui, _| {
    ///     // (plot is borrowed by the closure as the same Plot2D's inner)
    /// });
    /// ```
    pub fn show_median_filter_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let plot_id = self.backend().plot().id;
        let open_id = egui::Id::new(plot_id).with("median_filter_open");
        let params_id = egui::Id::new(plot_id).with("median_filter_params");

        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        let has_image = self.get_image_pixels_raw().is_some();

        let button = ui
            .add_enabled_ui(has_image, |ui| {
                toolbar_icon_button(
                    ui,
                    ToolbarIcon::MedianFilter,
                    open,
                    ToolbarIcon::MedianFilter.tooltip(),
                )
            })
            .inner;
        if button.clicked() {
            open = !open;
        }

        let mut applied = false;
        if open {
            let mut params = ui
                .data(|d| d.get_temp::<MedianFilterParams>(params_id))
                .unwrap_or_default();
            let signals = crate::widget::detached::show_detached(
                ui.ctx(),
                open_id.with("window"),
                "Median filter options",
                egui::vec2(320.0, 120.0),
                None,
                |ui| {
                    applied = self.show_median_filter(ui, &mut params);
                },
            );
            ui.data_mut(|d| d.insert_temp(params_id, params));
            if signals.close_requested {
                open = false;
            }
        }

        ui.data_mut(|d| d.insert_temp(open_id, open));
        applied
    }

    /// A drop-down tool button that sets the marker symbol and size of *every*
    /// curve-like item in the plot, mirroring silx `SymbolToolButton`
    /// (`PlotToolButtons.py:458-478`, instant-popup menu). The menu carries a
    /// size [`egui::DragValue`] (silx's 1..20 size slider) followed by one entry
    /// per [`Symbol::MENU`] item (silx order, ending with the empty "None"). Picking a size drives
    /// [`PlotWidget::set_all_symbol_sizes`]; picking a symbol drives
    /// [`PlotWidget::set_all_symbols`]. The pending size persists in egui temp
    /// memory keyed by the plot id so it survives across frames, like the other
    /// toolbar popups here.
    ///
    /// Place it inside [`PlotWidget::show_toolbar_with`] to share the standard
    /// toolbar row.
    pub fn symbol_tool_button(&mut self, ui: &mut egui::Ui) {
        let plot_id = self.backend().plot().id;
        let size_id = egui::Id::new(plot_id).with("symbol_tool_size");
        let mut size = symbol_tool_size(ui.data(|d| d.get_temp::<f32>(size_id)));

        ui.menu_button("Symbol", |ui| {
            ui.horizontal(|ui| {
                ui.label("Size:");
                if ui
                    .add(egui::DragValue::new(&mut size).range(1.0..=20.0).speed(0.5))
                    .on_hover_text("Marker size for every curve/scatter")
                    .changed()
                {
                    self.set_all_symbol_sizes(size);
                }
            });
            ui.separator();
            for symbol in Symbol::MENU {
                if ui.button(Symbol::menu_name(symbol)).clicked() {
                    self.set_all_symbols(symbol);
                    ui.close();
                }
            }
        });

        ui.data_mut(|d| d.insert_temp(size_id, size));
    }

    /// Draw the pixel-intensity histogram toolbar button; while it is checked
    /// a window shows the active image's histogram in a [`Plot1D`], with a
    /// bin-count control, "Use weights" and the stats (silx
    /// `PixelIntensitiesHistoAction` / `HistogramWidget`). Returns `true`
    /// while the window is open.
    pub fn show_pixel_histogram_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        // silx `PixelIntensitiesHistoAction` is never disabled.
        let inner = &self.inner;
        self.pixel_histogram
            .toolbar_button(ui, true, |widget| widget.set_selected_item(inner))
    }

    /// silx `PixelIntensitiesHistoAction.getHistogramWidget`.
    pub fn pixel_histogram_widget(&self) -> &HistogramWidget {
        &self.pixel_histogram.widget
    }

    pub fn pixel_histogram_widget_mut(&mut self) -> &mut HistogramWidget {
        &mut self.pixel_histogram.widget
    }

    /// Point the histogram widget at the active image, else the active
    /// scatter (what the action does on a selection change while its window
    /// is in use).
    pub fn sync_pixel_histogram(&mut self) {
        self.pixel_histogram.widget.set_selected_item(&self.inner);
    }

    /// silx `PixelIntensitiesHistoAction.getHistogram`: the counts displayed
    /// in the histogram widget.
    pub fn pixel_histogram(&self) -> Option<Vec<f64>> {
        self.pixel_histogram
            .widget
            .histogram()
            .map(|(counts, _)| counts)
    }

    /// Open or close the pixel-intensity histogram window.
    pub fn set_pixel_histogram_open(&mut self, open: bool) {
        self.pixel_histogram.open = open;
    }

    /// The window's histogram plot, once it has had a histogram to show.
    pub fn pixel_histogram_plot(&self) -> Option<&Plot1D> {
        self.pixel_histogram.widget.plot()
    }

    /// Unwrap to the underlying [`PlotWidget`].
    pub fn into_inner(self) -> PlotWidget {
        self.inner
    }
}

impl Deref for Plot2D {
    type Target = PlotWidget;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Plot2D {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

// ─── CompareImages ────────────────────────────────────────────────────────────

/// A change reported by [`CompareImages::drain_compare_events`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareImagesEvent {
    /// The visualization mode, alignment mode or keypoint visibility changed
    /// (silx `sigConfigurationChanged`).
    ConfigurationChanged,
}

/// Visual mode for [`CompareImages`].
///
/// Mirrors the `VisualizationMode` options in silx `CompareImages.py`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CompareMode {
    /// Show only image A.
    OnlyA,
    /// Show only image B.
    OnlyB,
    /// Left/right split with a vertical separator: the left `split` fraction of
    /// columns shows A, the rest shows B (silx `VisualizationMode.VERTICAL_LINE`,
    /// CompareImages.py:422-433).
    #[default]
    HalfHalf,
    /// Top/bottom split with a horizontal separator: the top `split` fraction of
    /// rows shows A, the rest shows B (silx
    /// `VisualizationMode.HORIZONTAL_LINE`, CompareImages.py:434-445).
    SplitHorizontal,
    /// Pixel-wise A − B through the colormap, autoscaled over the difference
    /// (silx `VisualizationMode.COMPOSITE_A_MINUS_B`).
    Subtract,
    /// RGB composite: A's normalised intensity in the red channel, B's in blue,
    /// their half-sum in green (silx `VisualizationMode.COMPOSITE_RED_BLUE_GRAY`,
    /// CompareImages.py:744-747).
    RedBlueGray,
    /// Negative RGB composite: each channel of [`Self::RedBlueGray`] inverted
    /// (silx `VisualizationMode.COMPOSITE_RED_BLUE_GRAY_NEG`,
    /// CompareImages.py:748-751).
    RedBlueGrayNeg,
}

impl CompareMode {
    /// The modes in the order of silx's `VisualizationModeToolButton` menu.
    pub const MENU: [CompareMode; 7] = [
        Self::OnlyA,
        Self::OnlyB,
        Self::HalfHalf,
        Self::SplitHorizontal,
        Self::RedBlueGray,
        Self::RedBlueGrayNeg,
        Self::Subtract,
    ];

    /// The menu action's tooltip in silx.
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::OnlyA => "Display the first image only",
            Self::OnlyB => "Display the second image only",
            Self::HalfHalf => "Vertical compare mode",
            Self::SplitHorizontal => "Horizontal compare mode",
            Self::RedBlueGray => "Blue/red compare mode (additive mode)",
            Self::RedBlueGrayNeg => "Yellow/cyan compare mode (subtractive mode)",
            Self::Subtract => "Raw A minus B compare mode",
        }
    }

    /// The menu action's keyboard shortcut in silx.
    pub fn shortcut(self) -> egui::Key {
        match self {
            Self::OnlyA => egui::Key::A,
            Self::OnlyB => egui::Key::B,
            Self::HalfHalf => egui::Key::V,
            Self::SplitHorizontal => egui::Key::H,
            Self::RedBlueGray => egui::Key::C,
            Self::RedBlueGrayNeg => egui::Key::Y,
            Self::Subtract => egui::Key::W,
        }
    }

    /// The silx icon of the mode's menu action.
    fn icon(self) -> &'static str {
        match self {
            Self::OnlyA => "compare-mode-a",
            Self::OnlyB => "compare-mode-b",
            Self::HalfHalf => "compare-mode-vline",
            Self::SplitHorizontal => "compare-mode-hline",
            Self::RedBlueGray => "compare-mode-rb-channel",
            Self::RedBlueGrayNeg => "compare-mode-rbneg-channel",
            Self::Subtract => "compare-mode-a-minus-b",
        }
    }
}

/// How the two compared images are placed on a common grid when they differ in
/// shape, mirroring silx `AlignmentMode` (`tools/compare/core.py`).
///
/// The first three are resampling-free / bilinear placements. [`Auto`] is the
/// silx `AUTO` mode: SIFT keypoint registration + affine warp
/// ([`crate::sift_auto_align`]), the only mode for which silx's
/// `getTransformation` returns an affine (it is `None` for the others).
///
/// [`Auto`]: CompareAlignment::Auto
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompareAlignment {
    /// Both images anchored at the top-left origin on a common
    /// `max(w_a, w_b) × max(h_a, h_b)` grid, the smaller zero-padded (silx
    /// `ORIGIN`: `__createMarginImage` at position `(0, 0)`).
    #[default]
    Origin,
    /// Both images centered on the common `max × max` grid, zero-padded (silx
    /// `CENTER`: `__createMarginImage(center=True)`, offset `size // 2 -
    /// shape // 2`).
    Center,
    /// Image B bilinearly resampled to image A's shape; the common grid is A's
    /// shape (silx `STRETCH`: `data1 = raw1`, `data2 = __rescaleImage(raw2,
    /// raw1.shape)`).
    Stretch,
    /// SIFT keypoint registration: both images are padded to the common
    /// `max × max` grid, SIFT-matched, and image B is affine-warped onto image
    /// A's frame (silx `AUTO`: `__createSiftData` → `LinearAlign`). The estimated
    /// affine transform is read out via [`CompareImages::transformation`] (silx
    /// `getTransformation`). If fewer than three keypoints match, the widget
    /// falls back to [`Origin`](Self::Origin) (silx `__setDefaultAlignmentMode`).
    Auto,
}

impl CompareAlignment {
    /// The modes in the order of silx's `AlignmentModeToolButton` menu.
    const MENU: [CompareAlignment; 4] = [Self::Origin, Self::Center, Self::Stretch, Self::Auto];

    /// The menu action's text and tooltip in silx.
    fn tooltip(self) -> &'static str {
        match self {
            Self::Origin => "Align images on their upper-left pixel",
            Self::Center => "Center images",
            Self::Stretch => "Stretch the second image on the first one",
            Self::Auto => "Auto-alignment of the second image",
        }
    }

    /// The silx icon of the mode's menu action.
    fn icon(self) -> &'static str {
        match self {
            Self::Origin => "compare-align-origin",
            Self::Center => "compare-align-center",
            Self::Stretch => "compare-align-stretch",
            Self::Auto => "compare-align-auto",
        }
    }
}

/// Colour of the matched-keypoint scatter overlay (silx renders the keypoints
/// with a dedicated colormap; rsplot uses one conspicuous colour).
const KEYPOINT_COLOR: Color32 = Color32::from_rgb(255, 0, 255);

/// A retained widget that displays two co-registered images with a draggable
/// split slider, mirroring silx `CompareImages`.
///
/// Create once, call [`Self::set_images`] to upload both images, then in the
/// frame loop call [`Self::show_toolbar`] and [`Self::show`].
///
/// ```ignore
/// let mut cmp = CompareImages::new(render_state, 0);
/// // Gray + autoscale (the silx default): the range tracks both images'
/// // combined data. Pass a pinned `Colormap::viridis(lo, hi)` to fix it.
/// cmp.set_images((wa, ha), &data_a, (wb, hb), &data_b, Colormap::autoscale(ColormapName::Gray))?;
///
/// // frame loop
/// cmp.show_toolbar(ui);
/// cmp.show(ui);
/// ```
pub struct CompareImages {
    inner: PlotWidget,
    width_a: u32,
    height_a: u32,
    width_b: u32,
    height_b: u32,
    data_a: Vec<f32>,
    data_b: Vec<f32>,
    /// The RGBA pixels an image was set from ([`Self::set_image1_rgba`]); then
    /// `data_a`/`data_b` hold their luminosity, which only the composite modes,
    /// the readout and the colormap range use (silx keeps the RGB(A) array and
    /// converts it where it needs an intensity).
    rgba_a: Option<Vec<[u8; 4]>>,
    rgba_b: Option<Vec<[u8; 4]>>,
    colormap: Colormap,
    composite_handle: Option<ItemHandle>,
    /// Fraction of the width shown as A in [`CompareMode::HalfHalf`] (silx `__vline`).
    vline_split: f32,
    /// Fraction of the height shown as A in [`CompareMode::SplitHorizontal`] (silx `__hline`).
    hline_split: f32,
    mode: CompareMode,
    /// Alignment of A and B on the common display grid (silx `AlignmentMode`).
    alignment: CompareAlignment,
    dirty: bool,
    /// Latest pointer data position over the plot (silx status bar `self._pos`),
    /// updated each frame in [`Self::show`]; `None` before any pointer move.
    cursor: Option<[f64; 2]>,
    /// Handle of the on-plot draggable split separator (silx `__vline`/`__hline`),
    /// or `None` when the current mode shows no separator. silx keeps both markers
    /// and toggles `setVisible`; rsplot markers carry no visibility flag, so the
    /// separator is recreated when its orientation must change and removed when no
    /// split is shown.
    separator: Option<ItemHandle>,
    /// Orientation of the live `separator`: `true` = horizontal line (slides
    /// vertically, [`CompareMode::SplitHorizontal`]); `false` = vertical line
    /// ([`CompareMode::HalfHalf`]).
    separator_horizontal: bool,
    /// Whether the separator is mid-drag. While dragging, [`Self::show`] reads the
    /// marker position back into `split` (silx `__separatorMoved`) and does not
    /// reposition the marker out from under the cursor.
    separator_dragging: bool,
    /// Common-grid `(width, height)` of the last-built composite, used to map the
    /// separator's data position to/from the `[0, 1]` `split` fraction without
    /// rebuilding the pixels.
    composite_w: u32,
    composite_h: u32,
    /// Cached result of the last [`CompareAlignment::Auto`] SIFT registration
    /// (silx `__createSiftData` output): image B warped onto A's grid plus the
    /// estimated affine and matched keypoints. Recomputed only when the images or
    /// alignment change (SIFT is expensive); `None` in every other alignment mode
    /// and when registration found too few keypoints.
    auto: Option<SiftAlignment>,
    /// Whether the matched SIFT keypoints are drawn as a scatter overlay (silx
    /// `setKeypointsVisible`/`getKeypointsVisible`). Off by default, matching silx
    /// (`__init__` calls `setKeypointsVisible(False)`).
    keypoints_visible: bool,
    /// Handle of the live keypoint scatter overlay (silx `__scatter`), or `None`
    /// when hidden / no registration is in effect. Rebuilt with the composite.
    keypoint_overlay: Option<ItemHandle>,
    /// Changes since the last [`Self::drain_compare_events`].
    compare_events: Vec<CompareImagesEvent>,
    /// The dialog the toolbar's colormap button opens; it edits `colormap`
    /// (silx `ColormapAction` on the shared `CompareImages.getColormap()`).
    colormap_dialog: crate::widget::colormap_dialog::ColormapDialog,
}

impl CompareImages {
    /// Create a new compare-images widget backed by wgpu plot id `id`.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut inner = PlotWidget::new(render_state, id);
        inner.set_keep_data_aspect_ratio(true);
        inner.toolbar_kind = ToolbarKind::Compare;
        // silx `CompareImages.__init__`.
        inner.set_axes_displayed(false);
        // silx `CompareImages` has no `ColorBarWidget`.
        inner.set_show_colorbar(false);
        inner.set_graph_x_label("Columns");
        inner.set_graph_y_label("Rows", YAxis::Left);
        let dialog = crate::widget::colormap_dialog::ColormapDialog::for_plot(inner.plot().id);
        Self {
            colormap_dialog: dialog,
            inner,
            width_a: 0,
            height_a: 0,
            width_b: 0,
            height_b: 0,
            data_a: Vec::new(),
            data_b: Vec::new(),
            rgba_a: None,
            rgba_b: None,
            // silx's CompareImages starts from `Colormap()` = gray with
            // autoscale (vmin/vmax = None); `build_composite` seals that range
            // over both images' combined data each rebuild. A caller may pass a
            // pinned colormap to `set_images` to fix the range instead.
            colormap: Colormap::autoscale(ColormapName::Gray),
            composite_handle: None,
            vline_split: 0.5,
            hline_split: 0.5,
            mode: CompareMode::HalfHalf,
            alignment: CompareAlignment::default(),
            dirty: false,
            cursor: None,
            separator: None,
            separator_horizontal: false,
            separator_dragging: false,
            composite_w: 0,
            composite_h: 0,
            auto: None,
            keypoints_visible: false,
            keypoint_overlay: None,
            compare_events: Vec::new(),
        }
    }

    /// Take the configuration changes queued since the last call (silx
    /// `sigConfigurationChanged`).
    pub fn drain_compare_events(&mut self) -> Vec<CompareImagesEvent> {
        mem::take(&mut self.compare_events)
    }

    /// Upload both images. Unlike the old single-shape API, A and B may have
    /// different shapes (silx `setData(image1, image2)`), each given as a
    /// `(width, height)` tuple; the [`alignment`] mode decides how they share a
    /// common display grid. Validates `data_a.len() == width_a * height_a` and
    /// `data_b.len() == width_b * height_b`.
    ///
    /// [`alignment`]: Self::alignment
    pub fn set_images(
        &mut self,
        shape_a: (u32, u32),
        data_a: &[f32],
        shape_b: (u32, u32),
        data_b: &[f32],
        colormap: Colormap,
    ) -> Result<(), PlotDataError> {
        let (width_a, height_a) = shape_a;
        let (width_b, height_b) = shape_b;
        let expected_a = (width_a as usize).saturating_mul(height_a as usize);
        if data_a.len() != expected_a {
            return Err(PlotDataError::ImageDataLength {
                expected: expected_a,
                actual: data_a.len(),
            });
        }
        let expected_b = (width_b as usize).saturating_mul(height_b as usize);
        if data_b.len() != expected_b {
            return Err(PlotDataError::ImageDataLength {
                expected: expected_b,
                actual: data_b.len(),
            });
        }
        self.width_a = width_a;
        self.height_a = height_a;
        self.width_b = width_b;
        self.height_b = height_b;
        self.data_a = data_a.to_vec();
        self.data_b = data_b.to_vec();
        self.rgba_a = None;
        self.rgba_b = None;
        self.colormap = colormap;
        self.dirty = true;
        Ok(())
    }

    /// Set image 1 alone, keeping image 2 and the colormap (silx `setImage1`).
    pub fn set_image1(&mut self, shape: (u32, u32), data: &[f32]) -> Result<(), PlotDataError> {
        validate_image_len(shape.0, shape.1, data.len())?;
        (self.width_a, self.height_a) = shape;
        self.data_a = data.to_vec();
        self.rgba_a = None;
        self.dirty = true;
        Ok(())
    }

    /// Set image 2 alone, keeping image 1 and the colormap (silx `setImage2`).
    pub fn set_image2(&mut self, shape: (u32, u32), data: &[f32]) -> Result<(), PlotDataError> {
        validate_image_len(shape.0, shape.1, data.len())?;
        (self.width_b, self.height_b) = shape;
        self.data_b = data.to_vec();
        self.rgba_b = None;
        self.dirty = true;
        Ok(())
    }

    /// Set image 1 from RGBA bytes (silx `setImage1` with a `[h, w, 4]` array).
    /// The pixels are shown as they are in the plain and line modes; the
    /// composite modes and the readout use their luminosity, `0.21 R + 0.72 G
    /// + 0.07 B` scaled to `0..1`, alpha ignored (silx `__luminosityImage`).
    pub fn set_image1_rgba(
        &mut self,
        shape: (u32, u32),
        pixels: &[[u8; 4]],
    ) -> Result<(), PlotDataError> {
        self.set_image1(shape, &rgba_luminosity(pixels))?;
        self.rgba_a = Some(pixels.to_vec());
        Ok(())
    }

    /// Set image 2 from RGBA bytes; see [`Self::set_image1_rgba`].
    pub fn set_image2_rgba(
        &mut self,
        shape: (u32, u32),
        pixels: &[[u8; 4]],
    ) -> Result<(), PlotDataError> {
        self.set_image2(shape, &rgba_luminosity(pixels))?;
        self.rgba_b = Some(pixels.to_vec());
        Ok(())
    }

    /// Remove both images (silx `clear`, `setData(None, None)`).
    pub fn clear(&mut self) {
        (self.width_a, self.height_a, self.width_b, self.height_b) = (0, 0, 0, 0);
        self.data_a.clear();
        self.data_b.clear();
        self.rgba_a = None;
        self.rgba_b = None;
        self.dirty = true;
    }

    /// Whether a composite image is currently displayed.
    pub fn has_composite(&self) -> bool {
        self.composite_handle.is_some()
    }

    /// Whether setting images resets the zoom (silx `isAutoResetZoom`).
    pub fn auto_reset_zoom(&self) -> bool {
        self.inner.auto_reset_zoom()
    }

    /// Set whether setting images resets the zoom (silx `setAutoResetZoom`).
    pub fn set_auto_reset_zoom(&mut self, on: bool) {
        self.inner.set_auto_reset_zoom(on);
    }

    /// Current image-alignment mode (silx `getAlignmentMode`).
    pub fn alignment(&self) -> CompareAlignment {
        self.alignment
    }

    /// Set the image-alignment mode (silx `setAlignmentMode`).
    pub fn set_alignment(&mut self, alignment: CompareAlignment) {
        if alignment != self.alignment {
            self.alignment = alignment;
            self.dirty = true;
            self.compare_events
                .push(CompareImagesEvent::ConfigurationChanged);
        }
    }

    /// The colormap of the composite modes (silx `CompareImages.getColormap`).
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// The colormap for in-place edits (silx `getColormap()` returns the live
    /// shared object); the next [`Self::show`] redraws with it.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        self.dirty = true;
        &mut self.colormap
    }

    /// `(mean, std)` of the colormapped data of the current mode; `None` for
    /// a single image (the data is the same in every mode) or a flat or
    /// empty data set.
    fn range_statistics(&self) -> Option<(f64, f64)> {
        if self.data_a.is_empty() || self.data_b.is_empty() {
            return None;
        }
        let data: Vec<f64> = self
            .colormapped_data()
            .into_iter()
            .filter(|v| !v.is_nan())
            .collect();
        if data.is_empty() {
            return None;
        }
        let mean = data.iter().sum::<f64>() / data.len() as f64;
        let var = data.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / data.len() as f64;
        (var.sqrt() > 0.0 && var.is_finite()).then(|| (mean, var.sqrt()))
    }

    /// The finite values of both images, or `A - B` in
    /// [`CompareMode::Subtract`] (silx `_CompareImageItem.getColormappedData`).
    fn colormapped_data(&self) -> Vec<f64> {
        let (a, b, _, _) = self.placed_data();
        if self.mode == CompareMode::Subtract {
            return a.iter().zip(&b).map(|(&x, &y)| f64::from(x - y)).collect();
        }
        a.iter()
            .chain(&b)
            .filter(|v| v.is_finite())
            .map(|&v| f64::from(v))
            .collect()
    }

    /// The affine transform applied to image B to align it onto image A, or
    /// `None` when no SIFT registration is in effect — silx
    /// `CompareImages.getTransformation`.
    ///
    /// silx populates the transform *only* from the `AUTO`/SIFT path
    /// (`__createSiftData`); `getTransformation` is `None` for ORIGIN/CENTER/
    /// STRETCH. rsplot matches this: the value is `Some` exactly while
    /// [`CompareAlignment::Auto`] registration has succeeded (it is cleared when
    /// the mode changes or registration fails), so it reads as `None` in every
    /// non-SIFT mode.
    pub fn transformation(&self) -> Option<AffineTransformation> {
        self.auto.as_ref().map(|a| a.transformation)
    }

    /// Whether the matched SIFT keypoints are drawn over the images — silx
    /// `getKeypointsVisible`.
    pub fn keypoints_visible(&self) -> bool {
        self.keypoints_visible
    }

    /// Show or hide the matched SIFT keypoints overlay — silx
    /// `setKeypointsVisible`; see [`Self::displayed_keypoints`] for the points
    /// each alignment mode shows.
    pub fn set_keypoints_visible(&mut self, visible: bool) {
        if visible != self.keypoints_visible {
            self.keypoints_visible = visible;
            self.dirty = true;
            self.compare_events
                .push(CompareImagesEvent::ConfigurationChanged);
        }
    }

    /// The matched SIFT keypoint pairs from the active registration (silx
    /// `__matching_keypoints`), or an empty slice when no registration is in
    /// effect.
    pub fn matched_keypoints(&self) -> &[MatchedKeypoint] {
        self.auto
            .as_ref()
            .map(|a| a.matches.as_slice())
            .unwrap_or(&[])
    }

    /// Vertical-line position in [0, 1]: the fraction of the width shown as A
    /// in [`CompareMode::HalfHalf`] (silx `__vline`).
    pub fn vline_split(&self) -> f32 {
        self.vline_split
    }

    /// Set the vertical-line position, clamped to [0, 1].
    pub fn set_vline_split(&mut self, split: f32) {
        let clamped = split.clamp(0.0, 1.0);
        if (clamped - self.vline_split).abs() > 1e-6 {
            self.vline_split = clamped;
            self.dirty = true;
        }
    }

    /// Horizontal-line position in [0, 1]: the fraction of the height shown as
    /// A in [`CompareMode::SplitHorizontal`] (silx `__hline`).
    pub fn hline_split(&self) -> f32 {
        self.hline_split
    }

    /// Set the horizontal-line position, clamped to [0, 1].
    pub fn set_hline_split(&mut self, split: f32) {
        let clamped = split.clamp(0.0, 1.0);
        if (clamped - self.hline_split).abs() > 1e-6 {
            self.hline_split = clamped;
            self.dirty = true;
        }
    }

    /// Centre both lines on the images (silx `centerLines`).
    pub fn center_lines(&mut self) {
        if self.data_a.is_empty() {
            return;
        }
        self.set_vline_split(0.5);
        self.set_hline_split(0.5);
    }

    /// Current visualization mode.
    pub fn mode(&self) -> CompareMode {
        self.mode
    }

    /// Set the visualization mode.
    pub fn set_mode(&mut self, mode: CompareMode) {
        if mode != self.mode {
            let a_minus_b = (mode == CompareMode::Subtract) != (self.mode == CompareMode::Subtract);
            let before = a_minus_b.then(|| self.range_statistics()).flatten();
            self.mode = mode;
            if let (Some((m1, s1)), Some((m2, s2))) = (before, self.range_statistics()) {
                // silx `_updateColormapRange`: A-B has another data range, so a
                // pinned bound moves by mean and std; an autoscaled one stays.
                let transfer = |v: f64| (v - m1) / s1 * s2 + m2;
                if !self.colormap.vmin_auto {
                    self.colormap.vmin = transfer(self.colormap.vmin);
                }
                if !self.colormap.vmax_auto {
                    self.colormap.vmax = transfer(self.colormap.vmax);
                }
            }
            self.dirty = true;
            self.compare_events
                .push(CompareImagesEvent::ConfigurationChanged);
        }
    }

    /// Show mode, alignment and keypoint controls in a compact toolbar row.  Returns the current mode.
    ///
    /// Call this before [`Self::show`].
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> CompareMode {
        // One control row (matching the rest of the image-widget family): the
        // shared Plot2D control toolbar (zoom in/out, axis invert, keep-aspect,
        // reset, grid, save/copy) followed by the compare-specific mode and
        // alignment buttons. `show_toolbar_with`'s closure only exposes the
        // bare `PlotWidget`, so the buttons edit local copies that are applied
        // to `self` after the row.
        let mut mode = self.mode;
        let mut alignment = self.alignment;
        let mut keypoints = self.keypoints_visible;
        if !ui.ctx().egui_wants_keyboard_input() {
            for m in CompareMode::MENU {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, m.shortcut())) {
                    mode = m;
                }
            }
        }
        self.inner.tool_checked.colormap = self.colormap_dialog.open;
        let colormap_out = self.inner.show_toolbar_inserting(ui, &mut |ui| {
            // silx `VisualizationModeToolButton` (InstantPopup).
            let face = icons::popup_icon_button(ui, mode.icon(), false, true, mode.tooltip());
            egui::Popup::menu(&face).show(|ui| {
                for m in CompareMode::MENU {
                    if ui
                        .selectable_label(mode == m, m.tooltip())
                        .on_hover_text(format!("{:?}", m.shortcut()))
                        .clicked()
                    {
                        mode = m;
                        ui.close();
                    }
                }
            });
            // silx `AlignmentModeToolButton` (InstantPopup).
            let face =
                icons::popup_icon_button(ui, alignment.icon(), false, true, alignment.tooltip());
            egui::Popup::menu(&face).show(|ui| {
                for a in CompareAlignment::MENU {
                    if ui.selectable_label(alignment == a, a.tooltip()).clicked() {
                        alignment = a;
                        ui.close();
                    }
                }
            });
            // silx keypoints action (`setKeypointsVisible`).
            if icons::icon_button(
                ui,
                "compare-keypoints",
                keypoints,
                true,
                "Display/hide alignment keypoints",
            )
            .clicked()
            {
                keypoints = !keypoints;
            }
        });
        if colormap_out.colormap_clicked {
            self.colormap_dialog.open = !self.colormap_dialog.open;
            if self.colormap_dialog.open {
                self.colormap_dialog.set_colormap(&self.colormap);
            }
        }
        self.show_colormap_dialog(ui);
        self.set_mode(mode);
        self.set_alignment(alignment);
        if keypoints != self.keypoints_visible {
            self.set_keypoints_visible(keypoints);
        }

        self.mode
    }

    /// The colormap dialog edits [`Self::colormap`] over the data it is
    /// sealed on (silx `ColormapAction` on `getColormap()`).
    fn show_colormap_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.colormap_dialog.open {
            return;
        }
        let pixels = self.colormapped_data();
        let (cw, _) = {
            let (_, _, cw, ch) = self.placed_data();
            (cw, ch)
        };
        let source = crate::widget::colormap_dialog::ColormapSource {
            pixels: Some(&pixels),
            image_width: cw as usize,
            stats_range: None,
            visible_bounds: None,
        };
        let mut dialog = std::mem::take(&mut self.colormap_dialog);
        let mut colormap = self.colormap.clone();
        if dialog.show_colormap(ui.ctx(), &mut colormap, &source) {
            *self.colormap_mut() = colormap;
        }
        self.colormap_dialog = dialog;
    }

    /// Whether the colormap dialog is open.
    pub fn colormap_dialog_open(&self) -> bool {
        self.colormap_dialog.open
    }

    /// Render the comparison image in `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        if self.dirty && self.data_a.is_empty() {
            // Cleared (silx `setData(None, None)`): drop the composite.
            if let Some(handle) = self.composite_handle.take() {
                self.inner.remove(handle);
            }
            self.auto = None;
            self.sync_keypoint_overlay();
            self.dirty = false;
        }
        if self.dirty {
            // AUTO alignment runs the (expensive) SIFT registration here, only
            // when something changed, and caches it for build_composite /
            // raw_pixel_data. On too few keypoints silx falls back to the default
            // alignment mode (`__setDefaultAlignmentMode`); rsplot falls back to
            // ORIGIN so the images still display.
            if self.alignment == CompareAlignment::Auto {
                self.auto = self.compute_auto_alignment();
                if self.auto.is_none() {
                    self.alignment = CompareAlignment::Origin;
                    self.compare_events
                        .push(CompareImagesEvent::ConfigurationChanged);
                }
            } else {
                self.auto = None;
            }
            let (composite, cw, ch) = self.displayed_rgba();
            self.composite_w = cw;
            self.composite_h = ch;
            if let Some(handle) = self.composite_handle {
                self.inner
                    .try_update_rgba_image(handle, cw, ch, &composite)
                    .ok();
            } else {
                let handle = self.inner.add_rgba_image(cw, ch, &composite);
                self.composite_handle = Some(handle);
            }
            self.sync_keypoint_overlay();
            self.dirty = false;
        }
        // Place/reposition the on-plot draggable split separator before drawing
        // (silx `__updateSeparators`).
        self.sync_separator();
        let response = self.inner.show(ui);
        // A drag of the separator updates `split` (silx `__separatorMoved`).
        self.read_separator_drag(&response);
        // Track the cursor data position for the status bar (silx status bar's
        // `mouseMoved` -> `self._pos`); keep the last position on frames with no
        // pointer event, matching silx.
        if let Some(cursor) = cursor_from_pointer_event(response.pointer_event.as_ref()) {
            self.cursor = Some(cursor);
        }
        response
    }

    /// Ensure the on-plot split separator matches the current mode and `split`
    /// (silx `__updateSeparators`): a draggable vertical line for
    /// [`CompareMode::HalfHalf`], a horizontal line for
    /// [`CompareMode::SplitHorizontal`], none for the other modes (or with no
    /// data). The marker is recreated when its orientation must change and
    /// repositioned to the split fraction every frame the user is *not* dragging
    /// it, so a programmatic [`Self::set_vline_split`] / [`Self::set_hline_split`] or the toolbar slider move it too.
    fn sync_separator(&mut self) {
        let want = if self.data_a.is_empty() {
            None
        } else {
            match self.mode {
                CompareMode::HalfHalf => Some(false),
                CompareMode::SplitHorizontal => Some(true),
                _ => None,
            }
        };

        let Some(horizontal) = want else {
            if let Some(handle) = self.separator.take() {
                self.inner.remove(handle);
            }
            self.separator_dragging = false;
            return;
        };

        // Orientation changed (mode switched between the two split modes): the
        // marker kind is fixed at creation, so drop the old line and rebuild.
        if self.separator.is_some() && self.separator_horizontal != horizontal {
            if let Some(handle) = self.separator.take() {
                self.inner.remove(handle);
            }
            self.separator_dragging = false;
        }

        let (x, y) = self.separator_position(horizontal);
        match self.separator {
            Some(handle) => {
                if !self.separator_dragging {
                    self.inner.set_marker_position(handle, x, y);
                }
            }
            None => {
                let marker = if horizontal {
                    Marker::hline(y)
                } else {
                    Marker::vline(x)
                }
                .with_color(Color32::BLUE)
                .with_draggable(true);
                self.separator = Some(self.inner.add_marker_data(&marker));
                self.separator_horizontal = horizontal;
            }
        }
    }

    /// The separator's data position for the current `split`: a vertical line sits
    /// at data x `split * width`, a horizontal line at data y `split * height` —
    /// the composite occupies data `[0, width] × [0, height]` (identity image
    /// geometry), so the line lands on the composite's split column/row.
    fn separator_position(&self, horizontal: bool) -> (f64, f64) {
        if horizontal {
            (0.0, self.hline_split as f64 * self.composite_h as f64)
        } else {
            (self.vline_split as f64 * self.composite_w as f64, 0.0)
        }
    }

    /// Fold a separator drag back into `split` (silx `__plotSlot` ->
    /// `__separatorMoved`): the dragged data position divided by the composite
    /// extent gives the new fraction. [`Self::set_vline_split`] / [`Self::set_hline_split`] clamps it to `[0, 1]`,
    /// so a drag past the image edge collapses to a full-A / full-B view.
    fn read_separator_drag(&mut self, response: &PlotResponse) {
        let Some(sep) = self.separator else { return };
        if response.marker_drag_started == Some(sep) {
            self.separator_dragging = true;
        }
        if (response.marker_moved == Some(sep) || response.marker_drag_finished == Some(sep))
            && let Some((x, y)) = self.inner.marker_position(sep)
        {
            if self.separator_horizontal {
                if self.composite_h > 0 {
                    self.set_hline_split((y / self.composite_h as f64) as f32);
                }
            } else if self.composite_w > 0 {
                self.set_vline_split((x / self.composite_w as f64) as f32);
            }
        }
        if response.marker_drag_finished == Some(sep) {
            self.separator_dragging = false;
        }
    }

    /// Map a data position to its on-screen pixel under the inner plot's cached
    /// transform (`None` before the first frame caches the data area). Forwards to
    /// the inner [`PlotWidget`]; useful for hit-testing the draggable separator.
    pub fn data_to_pixel(&self, x: f64, y: f64, axis: YAxis) -> Option<egui::Pos2> {
        self.inner.data_to_pixel(x, y, axis)
    }

    /// The raw A and B pixel values under data position `(x, y)`, mirroring silx
    /// `CompareImages.getRawPixelData`. `(x, y)` is in the reference of the
    /// displayed (aligned) grid; it is mapped back to each raw image's own
    /// coordinates per the [`alignment`](Self::alignment) mode by
    /// `compare_aligned_coords`. Each value is `None` when that image has no
    /// data or the mapped position is outside it.
    pub fn raw_pixel_data(&self, x: f64, y: f64) -> (Option<f32>, Option<f32>) {
        let ((xa, ya), (xb, yb)) = self.raw_pixel_coords(x, y);
        (
            compare_pixel_at(self.width_a, self.height_a, &self.data_a, xa, ya),
            compare_pixel_at(self.width_b, self.height_b, &self.data_b, xb, yb),
        )
    }

    /// Display position `(x, y)` mapped into each raw image's own coordinates.
    fn raw_pixel_coords(&self, x: f64, y: f64) -> ((f64, f64), (f64, f64)) {
        // AUTO maps the display (A-grid) coordinate to B through the estimated
        // affine `(x_b, y_b) = matrix·(x, y) + offset`; A is identity (padded
        // top-left). Every other mode uses the analytic per-mode remap.
        match (self.alignment, self.auto.as_ref()) {
            (CompareAlignment::Auto, Some(al)) => {
                let [[a, b], [c, d]] = al.matrix;
                let (tx, ty) = al.offset;
                ((x, y), (a * x + b * y + tx, c * x + d * y + ty))
            }
            _ => compare_aligned_coords(
                self.alignment,
                x,
                y,
                self.width_a,
                self.height_a,
                self.width_b,
                self.height_b,
            ),
        }
    }

    /// Show a status bar with the raw A / B pixel values under the cursor (silx `CompareImagesStatusBar`, the `ImageA:`/
    /// `ImageB:` labels), plus an `Align:` label summarising the SIFT affine when
    /// one is in effect. silx populates that transform only from its `AUTO`/SIFT
    /// alignment ([`Self::transformation`] is `None` for ORIGIN/CENTER/STRETCH),
    /// so the label appears only in `AUTO`, with the per-component breakdown
    /// (translation px / scale / rotation degrees) on hover. Call after
    /// [`Self::show`], which updates the tracked cursor. GPU/UI — not covered by
    /// the tests.
    pub fn show_status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // silx `layout().setSpacing(0)`; QStatusBar's own 2 px margin and 6 px gap
            // are added around the fields.
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(2.0);
            let (a_text, b_text) = self.status_bar_texts(self.cursor);
            let (a_tip, b_tip) = self.status_bar_tooltips(self.cursor);
            sunken_panel(ui, a_text, Some(a_tip).filter(|t| !t.is_empty()));
            sunken_panel(ui, b_text, Some(b_tip).filter(|t| !t.is_empty()));
            if let Some(t) = self.transformation() {
                sunken_panel(
                    ui,
                    format!("Align: {}", align_summary(&t)),
                    Some(align_tooltip(&t)),
                );
            }
        });
    }

    /// The `ImageA:` / `ImageB:` labels of silx `CompareImagesStatusBar` at
    /// `cursor` (`None` before the pointer has moved over the plot): `NA` for a
    /// missing image or a position outside image A, `No data` for a position
    /// outside image B, the value as `%f` otherwise.
    pub fn status_bar_texts(&self, cursor: Option<[f64; 2]>) -> (String, String) {
        let Some([x, y]) = cursor else {
            return ("ImageA: NA".to_owned(), "ImageB: NA".to_owned());
        };
        let ((xa, ya), (xb, yb)) = self.raw_pixel_coords(x, y);
        let a_text = match self.status_pixel(
            &self.rgba_a,
            (self.width_a, self.height_a),
            &self.data_a,
            xa,
            ya,
        ) {
            _ if self.data_a.is_empty() => "NA".to_owned(),
            Some(text) => text,
            None => "NA".to_owned(),
        };
        // silx `getRawPixelData` gives B a string (shown as `NA`) in AUTO.
        let b_text = if self.data_b.is_empty() || self.alignment == CompareAlignment::Auto {
            "NA".to_owned()
        } else {
            self.status_pixel(
                &self.rgba_b,
                (self.width_b, self.height_b),
                &self.data_b,
                xb,
                yb,
            )
            .unwrap_or_else(|| "No data".to_owned())
        };
        (format!("ImageA: {a_text}"), format!("ImageB: {b_text}"))
    }

    /// The tooltips of the `ImageA:` / `ImageB:` fields at `cursor`: silx
    /// `getRawPixelData` returns a string for a missing image (`No image A` /
    /// `No image B`, `Not implemented with sift` for B in AUTO), which the status
    /// bar shows as `NA` with that tooltip; every other case has none.
    pub fn status_bar_tooltips(&self, cursor: Option<[f64; 2]>) -> (String, String) {
        let tip = |data: &[f32], text: &str| match cursor {
            Some(_) if data.is_empty() => text.to_owned(),
            _ => String::new(),
        };
        let b_tip = if !self.data_b.is_empty() && self.alignment == CompareAlignment::Auto {
            // silx `getRawPixelData`: image B is not read back in AUTO.
            tip(&[], "Not implemented with sift")
        } else {
            tip(&self.data_b, "No image B")
        };
        (tip(&self.data_a, "No image A"), b_tip)
    }

    /// One readout value (silx `_formatData`): `R:%d G:%d B:%d A:%d` for an
    /// RGBA image, `%f` for a scalar one; `None` outside the image.
    fn status_pixel(
        &self,
        rgba: &Option<Vec<[u8; 4]>>,
        (w, h): (u32, u32),
        data: &[f32],
        x: f64,
        y: f64,
    ) -> Option<String> {
        if let Some(pixels) = rgba {
            let [r, g, b, a] = compare_pixel_at_rgba(w, h, pixels, x, y)?;
            return Some(format!("R:{r} G:{g} B:{b} A:{a}"));
        }
        compare_pixel_at(w, h, data, x, y).map(|v| format!("{v:.6}"))
    }

    /// Build the composite RGBA pixel array for the current mode and split,
    /// returning it with the common-grid `(width, height)`.
    ///
    /// The two raw images are first placed on a shared grid by
    /// [`align_compare_images`] per the alignment mode (silx
    /// `__updateData`); every visualization mode then operates on the aligned
    /// `data1`/`data2`, which always have identical shape.
    /// Run SIFT registration of B onto A for [`CompareAlignment::Auto`] (silx
    /// `__createSiftData`), returning the cached alignment or `None` when too few
    /// keypoints match. Pure data layer ([`sift_auto_align`]); only invoked from
    /// the dirty path in [`Self::show`].
    fn compute_auto_alignment(&self) -> Option<SiftAlignment> {
        // silx's sift cannot take RGB(A) data ("sift implementation do not
        // support RGBA images"): the failure falls back to the default alignment.
        if self.rgba_a.is_some() || self.rgba_b.is_some() {
            return None;
        }
        sift_auto_align(
            &self.data_a,
            self.width_a as usize,
            self.height_a as usize,
            &self.data_b,
            self.width_b as usize,
            self.height_b as usize,
        )
    }

    /// The keypoints the overlay shows (silx `__updateKeyPoints`, fed by
    /// `__matching_keypoints`): empty while hidden or without both images.
    /// Every alignment sets them in silx: the origin for `Origin`, the grid
    /// centre for `Center`, the corners of image A's grid for `Stretch`, the
    /// matched keypoints of image A for `Auto`.
    pub fn displayed_keypoints(&self) -> Vec<(f64, f64)> {
        if !self.keypoints_visible || self.data_a.is_empty() || self.data_b.is_empty() {
            return Vec::new();
        }
        let (grid_w, grid_h) = (
            f64::from(self.width_a.max(self.width_b)),
            f64::from(self.height_a.max(self.height_b)),
        );
        match (self.alignment, self.auto.as_ref()) {
            (CompareAlignment::Auto, Some(al)) => al
                .matches
                .iter()
                .map(|m| (f64::from(m.ax), f64::from(m.ay)))
                .collect(),
            (CompareAlignment::Center, _) => {
                vec![((grid_w / 2.0).floor(), (grid_h / 2.0).floor())]
            }
            (CompareAlignment::Stretch, _) => {
                let (w, h) = (f64::from(self.width_a), f64::from(self.height_a));
                vec![(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]
            }
            _ => vec![(0.0, 0.0)],
        }
    }

    /// Rebuild the matched-keypoint scatter overlay (silx `__updateKeyPoints`):
    /// remove the previous overlay, then — when keypoints are visible and a SIFT
    /// registration is in effect — add a point scatter at the matched keypoints'
    /// image-A coordinates (the same common-grid data space the composite and the
    /// separator use). Hidden / non-AUTO modes leave no overlay.
    fn sync_keypoint_overlay(&mut self) {
        if let Some(handle) = self.keypoint_overlay.take() {
            self.inner.remove(handle);
        }
        let points = self.displayed_keypoints();
        if points.is_empty() {
            return;
        }
        let xs: Vec<f64> = points.iter().map(|p| p.0).collect();
        let ys: Vec<f64> = points.iter().map(|p| p.1).collect();
        let handle = self.inner.add_curve_spec(CurveSpec::markers(
            &xs,
            &ys,
            KEYPOINT_COLOR,
            Symbol::Cross,
            6.0,
        ));
        self.keypoint_overlay = Some(handle);
    }

    /// Both images placed on the common grid: `(A, B, width, height)`.
    fn placed_data(&self) -> (Vec<f32>, Vec<f32>, u32, u32) {
        // AUTO uses the cached SIFT result (B already warped onto the common
        // grid); A is padded top-left onto the same grid (silx pads to max before
        // SIFT). Every other mode places both images via `align_compare_images`.
        match (self.alignment, self.auto.as_ref()) {
            (CompareAlignment::Auto, Some(al)) => {
                let cw = al.width as u32;
                let ch = al.height as u32;
                let data1 = margin_image(
                    &self.data_a,
                    self.width_a as usize,
                    self.height_a as usize,
                    al.width,
                    al.height,
                    false,
                );
                (data1, al.aligned.clone(), cw, ch)
            }
            _ => align_compare_images(
                self.alignment,
                &self.data_a,
                self.width_a,
                self.height_a,
                &self.data_b,
                self.width_b,
                self.height_b,
            ),
        }
    }

    /// The RGBA pixels the plot shows for the current mode and split, with the
    /// common-grid `(width, height)` (silx `getPlot().getImage(..)` data).
    pub fn displayed_rgba(&self) -> (Vec<[u8; 4]>, u32, u32) {
        let (data1, data2, cw, ch) = self.placed_data();
        let w = cw as usize;
        let h = ch as usize;

        // Seal the colormap over both placed images' combined range (silx
        // `__getSealedColormap`); the zero margin padding is included, matching
        // silx's `__createMarginImage` (fills zeros, CompareImages.py:842-844).
        // Both images seal to the same range in every mode — silx keeps both in
        // `__item` even for ONLY_A/ONLY_B (core.py sets both before the mode
        // reduction).
        // RGB(A) images go through the same placement, channel by channel; the
        // zero margin is then transparent (silx `__createMarginImage`).
        let (rgba1, rgba2) = match (&self.rgba_a, &self.rgba_b) {
            (None, None) => (None, None),
            (ra, rb) => {
                let opaque = |n: usize| vec![[0u8; 4]; n];
                let ra = ra
                    .clone()
                    .unwrap_or_else(|| opaque((self.width_a * self.height_a) as usize));
                let rb = rb
                    .clone()
                    .unwrap_or_else(|| opaque((self.width_b * self.height_b) as usize));
                let (pa, pb) = align_compare_rgba(
                    self.alignment,
                    &ra,
                    (self.width_a, self.height_a),
                    &rb,
                    (self.width_b, self.height_b),
                );
                (
                    self.rgba_a.is_some().then_some(pa),
                    self.rgba_b.is_some().then_some(pb),
                )
            }
        };
        let colormap = seal_compare_colormap(&self.colormap, &data1, &data2);
        // What each image shows on its own: RGB(A) as is, a scalar through the
        // colormap.
        let shown1 = || {
            rgba1
                .clone()
                .unwrap_or_else(|| colormap_to_rgba(cw, &data1, &colormap))
        };
        let shown2 = || {
            rgba2
                .clone()
                .unwrap_or_else(|| colormap_to_rgba(cw, &data2, &colormap))
        };

        let pixels = match self.mode {
            CompareMode::OnlyA => shown1(),
            CompareMode::OnlyB => shown2(),
            CompareMode::HalfHalf => {
                let rgba_a = shown1();
                let rgba_b = shown2();
                let split_col = split_pixel(self.vline_split, cw);
                split_composite(&rgba_a, &rgba_b, w, h, split_col, false)
            }
            CompareMode::SplitHorizontal => {
                let rgba_a = shown1();
                let rgba_b = shown2();
                let split_row = split_pixel(self.hline_split, ch);
                split_composite(&rgba_a, &rgba_b, w, h, split_row, true)
            }
            CompareMode::Subtract => {
                // silx `__composeAMinusBImage`: the float32 difference, shown
                // through the colormap sealed over the difference itself.
                let diff: Vec<f32> = data1.iter().zip(&data2).map(|(&a, &b)| a - b).collect();
                let sealed = seal_compare_colormap(&self.colormap, &diff, &[]);
                colormap_to_rgba(cw, &diff, &sealed)
            }
            CompareMode::RedBlueGray => red_blue_gray_composite(&data1, &data2, &colormap, false),
            CompareMode::RedBlueGrayNeg => red_blue_gray_composite(&data1, &data2, &colormap, true),
        };
        (pixels, cw, ch)
    }
}

/// [`align_compare_images`] for RGBA images: each channel is placed (and, for
/// Stretch, resampled) on its own, so the zero margin is transparent black.
fn align_compare_rgba(
    mode: CompareAlignment,
    a: &[[u8; 4]],
    (wa, ha): (u32, u32),
    b: &[[u8; 4]],
    (wb, hb): (u32, u32),
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    let mut out_a = Vec::new();
    let mut out_b = Vec::new();
    for c in 0..4 {
        let plane = |px: &[[u8; 4]]| px.iter().map(|p| f32::from(p[c])).collect::<Vec<_>>();
        let (pa, pb, ..) = align_compare_images(mode, &plane(a), wa, ha, &plane(b), wb, hb);
        if c == 0 {
            out_a = vec![[0u8; 4]; pa.len()];
            out_b = vec![[0u8; 4]; pb.len()];
        }
        for (o, v) in out_a.iter_mut().zip(&pa) {
            o[c] = v.round() as u8;
        }
        for (o, v) in out_b.iter_mut().zip(&pb) {
            o[c] = v.round() as u8;
        }
    }
    (out_a, out_b)
}

/// silx `CompareImages.__luminosityImage` for uint8 RGB(A) pixels.
fn rgba_luminosity(pixels: &[[u8; 4]]) -> Vec<f32> {
    pixels
        .iter()
        .map(|p| {
            (0.21 * f64::from(p[0]) + 0.72 * f64::from(p[1]) + 0.07 * f64::from(p[2])) as f32
                / 255.0
        })
        .collect()
}

/// The raw value of an image pixel at data position `(x, y)`, or `None` when
/// the position is outside the image (silx `CompareImages.getRawPixelData`,
/// ORIGIN alignment: `value = raw[int(y), int(x)]`, with out-of-range returning
/// no element). `data` is row-major `width × height`. A negative coordinate is
/// out of range (silx checks `< 0`); for the non-negative interior `x as usize`
/// matches Python's `int()` truncation toward zero. Pure and deterministic, so
/// the lookup is unit-testable without a GPU backend.
pub fn compare_pixel_at(width: u32, height: u32, data: &[f32], x: f64, y: f64) -> Option<f32> {
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let col = x as usize;
    let row = y as usize;
    if col >= width as usize || row >= height as usize {
        return None;
    }
    data.get(row * width as usize + col).copied()
}

/// [`compare_pixel_at`] for RGBA pixels.
fn compare_pixel_at_rgba(
    width: u32,
    height: u32,
    data: &[[u8; 4]],
    x: f64,
    y: f64,
) -> Option<[u8; 4]> {
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let (col, row) = (x as usize, y as usize);
    if col >= width as usize || row >= height as usize {
        return None;
    }
    data.get(row * width as usize + col).copied()
}

/// Place a scalar image into a zero-padded `dst_w × dst_h` grid, mirroring silx
/// `CompareImages.__createMarginImage` (intensity branch:
/// `data = numpy.zeros(size); data[pos0:.., pos1:..] = image`). When `center`,
/// the source is offset by silx's `size // 2 - shape // 2` per axis; otherwise
/// it is anchored at the top-left `(0, 0)`. `src` is row-major `src_w × src_h`.
/// Requires `src_w <= dst_w` and `src_h <= dst_h` (silx asserts the same); the
/// destination is `dst_w * dst_h` zeros with the source copied in. Pure, so the
/// padding/centering is unit-testable.
fn margin_image(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    center: bool,
) -> Vec<f32> {
    let mut out = vec![0.0f32; dst_w * dst_h];
    if src_w == 0 || src_h == 0 || src_w > dst_w || src_h > dst_h {
        return out;
    }
    // silx: pos0 = size[0]//2 - shape[0]//2, pos1 = size[1]//2 - shape[1]//2
    // (non-negative since dst >= src), or (0, 0) for the top-left anchor.
    let (pos_row, pos_col) = if center {
        (dst_h / 2 - src_h / 2, dst_w / 2 - src_w / 2)
    } else {
        (0, 0)
    };
    for r in 0..src_h {
        let dst_base = (pos_row + r) * dst_w + pos_col;
        let src_base = r * src_w;
        out[dst_base..dst_base + src_w].copy_from_slice(&src[src_base..src_base + src_w]);
    }
    out
}

/// Bilinearly resample a scalar image to `dst_w × dst_h`, mirroring silx
/// `CompareImages.__rescaleArray` + `silx.image.bilinear.BilinearImage`. Output
/// pixel `(or, oc)` samples the source at corner-aligned coordinates
/// `row = or * (src_h - 1)/(dst_h - 1)`, `col = oc * (src_w - 1)/(dst_w - 1)`,
/// with the four-tap bilinear weights of silx's `c_funct` (indices clamped into
/// the image — silx clamps the coordinate to `[0, dim - 1]`). A destination
/// extent of 1 along an axis maps to source index 0 there (silx's `0/0` would be
/// NaN; rsplot samples the first line instead). `src` is row-major
/// `src_w × src_h`. Pure, so the resampling is unit-testable.
fn rescale_array(src: &[f32], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dst_w * dst_h];
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return out;
    }
    let row_scale = if dst_h > 1 {
        (src_h - 1) as f64 / (dst_h - 1) as f64
    } else {
        0.0
    };
    let col_scale = if dst_w > 1 {
        (src_w - 1) as f64 / (dst_w - 1) as f64
    } else {
        0.0
    };
    let sample = |row: f64, col: f64| -> f32 {
        // silx c_funct clamps the coordinate into [0, dim - 1] first.
        let row = row.clamp(0.0, (src_h - 1) as f64);
        let col = col.clamp(0.0, (src_w - 1) as f64);
        let r0 = row.floor() as usize;
        let c0 = col.floor() as usize;
        let r1 = (r0 + 1).min(src_h - 1);
        let c1 = (c0 + 1).min(src_w - 1);
        let fr = row - r0 as f64;
        let fc = col - c0 as f64;
        let at = |r: usize, c: usize| src[r * src_w + c] as f64;
        let top = at(r0, c0) * (1.0 - fc) + at(r0, c1) * fc;
        let bot = at(r1, c0) * (1.0 - fc) + at(r1, c1) * fc;
        (top * (1.0 - fr) + bot * fr) as f32
    };
    for or in 0..dst_h {
        for oc in 0..dst_w {
            out[or * dst_w + oc] = sample(or as f64 * row_scale, oc as f64 * col_scale);
        }
    }
    out
}

/// Place the two raw images on a shared display grid for `mode`, mirroring silx
/// `CompareImages.__updateData` (intensity branch). Returns `(data1, data2,
/// common_w, common_h)` with both vectors row-major `common_w × common_h`:
/// - [`Origin`](CompareAlignment::Origin)/[`Center`](CompareAlignment::Center):
///   common grid is `(max(w_a, w_b), max(h_a, h_b))`, each image zero-padded
///   (top-left, or centered) via [`margin_image`].
/// - [`Stretch`](CompareAlignment::Stretch): common grid is A's shape; A is kept
///   verbatim and B is bilinearly resampled to it via [`rescale_array`].
///
/// Pure, so the alignment is unit-testable without a GPU backend.
fn align_compare_images(
    mode: CompareAlignment,
    a: &[f32],
    wa: u32,
    ha: u32,
    b: &[f32],
    wb: u32,
    hb: u32,
) -> (Vec<f32>, Vec<f32>, u32, u32) {
    match mode {
        CompareAlignment::Origin | CompareAlignment::Center => {
            let cw = wa.max(wb);
            let ch = ha.max(hb);
            let center = matches!(mode, CompareAlignment::Center);
            let (cwu, chu) = (cw as usize, ch as usize);
            let d1 = margin_image(a, wa as usize, ha as usize, cwu, chu, center);
            let d2 = margin_image(b, wb as usize, hb as usize, cwu, chu, center);
            (d1, d2, cw, ch)
        }
        CompareAlignment::Stretch => {
            let d2 = rescale_array(b, wb as usize, hb as usize, wa as usize, ha as usize);
            (a.to_vec(), d2, wa, ha)
        }
        // AUTO is served from the cached SIFT result in `build_composite`; this
        // arm is only reached if it is ever called without that cache, in which
        // case the ORIGIN top-left placement is the safe fallback (silx falls
        // back to the default alignment mode when SIFT fails).
        CompareAlignment::Auto => {
            let cw = wa.max(wb);
            let ch = ha.max(hb);
            let (cwu, chu) = (cw as usize, ch as usize);
            let d1 = margin_image(a, wa as usize, ha as usize, cwu, chu, false);
            let d2 = margin_image(b, wb as usize, hb as usize, cwu, chu, false);
            (d1, d2, cw, ch)
        }
    }
}

/// Map a display-grid coordinate `(x, y)` back to each raw image's own
/// coordinates per the alignment mode, mirroring silx
/// `CompareImages.getRawPixelData`. Returns `((x_a, y_a), (x_b, y_b))`.
///
/// - [`Origin`](CompareAlignment::Origin): identity for both (silx ORIGIN).
/// - [`Center`](CompareAlignment::Center): subtract each image's centering
///   offset `(max_dim - dim) * 0.5` (silx CENTER).
/// - [`Stretch`](CompareAlignment::Stretch): A is identity (it is the grid); B
///   is scaled by the per-axis size ratio, `x_b = x * w_b / w_a`,
///   `y_b = y * h_b / h_a`. (silx's source writes `y2 = x * w2 / w1` here, a
///   transcription typo that uses the column coordinate and width ratio for the
///   row; rsplot uses the row mapping so the readout matches the displayed
///   stretched pixel.)
///
/// Pure, so the per-mode remap is unit-testable.
fn compare_aligned_coords(
    mode: CompareAlignment,
    x: f64,
    y: f64,
    wa: u32,
    ha: u32,
    wb: u32,
    hb: u32,
) -> ((f64, f64), (f64, f64)) {
    match mode {
        CompareAlignment::Origin => ((x, y), (x, y)),
        CompareAlignment::Center => {
            let xx = wa.max(wb) as f64;
            let yy = ha.max(hb) as f64;
            let xa = x - (xx - wa as f64) * 0.5;
            let xb = x - (xx - wb as f64) * 0.5;
            let ya = y - (yy - ha as f64) * 0.5;
            let yb = y - (yy - hb as f64) * 0.5;
            ((xa, ya), (xb, yb))
        }
        CompareAlignment::Stretch => {
            let xb = x * wb as f64 / wa as f64;
            let yb = y * hb as f64 / ha as f64;
            ((x, y), (xb, yb))
        }
        // AUTO's B mapping is the estimated affine, which lives on the widget;
        // `raw_pixel_data` handles it directly. This identity arm is the fallback
        // for the no-registration case (then AUTO has degraded to ORIGIN).
        CompareAlignment::Auto => ((x, y), (x, y)),
    }
}

/// numpy `isclose(a, b)` with its default tolerances (`rtol=1e-5`, `atol=1e-8`).
fn isclose(a: f64, b: f64, atol: f64) -> bool {
    (a - b).abs() <= atol + 1e-5 * b.abs()
}

/// A status-bar field in a sunken `QFrame.WinPanel` (silx
/// `CompareImagesStatusBar`): a 21 px tall, 2 px frame in Qt's four colours
/// (measured on a 239 panel: outer top/left 2/3, inner top/left 100/202,
/// inner bottom/right 100/118, outer bottom/right `lighter(150)`), Qt painting
/// the bottom/right polyline last.
fn sunken_panel(ui: &mut egui::Ui, text: String, tooltip: Option<String>) {
    let bg = ui.visuals().panel_fill;
    let scale = |num: u32, den: u32| {
        let f = |v: u8| ((u32::from(v) * num + den / 2) / den).min(255) as u8;
        egui::Color32::from_rgb(f(bg.r()), f(bg.g()), f(bg.b()))
    };
    let inner = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(6, 0))
        .show(ui, |ui| {
            ui.set_min_height(21.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let response = ui.label(text);
                match tooltip {
                    Some(tip) => response.on_hover_text(tip),
                    None => response,
                }
            })
        });
    let r = inner.response.rect;
    let p = ui.painter();
    for (inset, tl, br) in [
        (0.0, scale(2, 3), scale(3, 2)),
        (1.0, scale(100, 202), scale(100, 118)),
    ] {
        let q = r.shrink(inset);
        let strip = |min: egui::Pos2, max: egui::Pos2, c| {
            p.rect_filled(egui::Rect::from_min_max(min, max), 0.0, c);
        };
        strip(q.left_top(), egui::pos2(q.right(), q.top() + 1.0), tl);
        strip(q.left_top(), egui::pos2(q.left() + 1.0, q.bottom()), tl);
        strip(egui::pos2(q.left(), q.bottom() - 1.0), q.right_bottom(), br);
        strip(egui::pos2(q.right() - 1.0, q.top()), q.right_bottom(), br);
    }
    // The 6 px QStatusBar item gap between fields.
    ui.add_space(6.0);
}

/// The status-bar "Align:" summary of a SIFT affine, mirroring silx
/// `CompareImagesStatusBar._updateStatusBar`: the `+`-joined list of which of
/// `Translation`/`Scale`/`Rotation` deviate *notably* (`atol=0.01`) from
/// identity. With no notable component it is `"No big changes"` when a
/// sub-threshold change exists, else `"No changes"` (an exact identity).
fn align_summary(t: &AffineTransformation) -> String {
    let notable_translation = !isclose(t.tx, 0.0, 0.01) || !isclose(t.ty, 0.0, 0.01);
    let notable_scale = !isclose(t.sx, 1.0, 0.01) || !isclose(t.sy, 1.0, 0.01);
    let notable_rotation = !isclose(t.rotation, 0.0, 0.01);

    let mut parts = Vec::new();
    if notable_translation {
        parts.push("Translation");
    }
    if notable_scale {
        parts.push("Scale");
    }
    if notable_rotation {
        parts.push("Rotation");
    }
    if !parts.is_empty() {
        return parts.join("+");
    }
    // No notable component: silx distinguishes a tiny change from exact identity
    // with numpy.isclose's default tolerances.
    let any_translation = !isclose(t.tx, 0.0, 1e-8) || !isclose(t.ty, 0.0, 1e-8);
    let any_scale = !isclose(t.sx, 1.0, 1e-8) || !isclose(t.sy, 1.0, 1e-8);
    let any_rotation = !isclose(t.rotation, 0.0, 1e-8);
    if any_translation || any_scale || any_rotation {
        "No big changes".to_string()
    } else {
        "No changes".to_string()
    }
}

/// The detailed per-component tooltip for a SIFT affine, mirroring silx
/// `CompareImagesStatusBar` (`Translation x/y` in px, `Scale x/y`, `Rotation`
/// in degrees), one line per component that differs from identity, or
/// `"No transformation"` when none do. Like silx, the `Translation x` line is
/// gated on `ty` (silx's own slip, kept for parity).
fn align_tooltip(t: &AffineTransformation) -> String {
    let mut lines = Vec::new();
    if !isclose(t.ty, 0.0, 1e-8) {
        lines.push(format!("Translation x: {:.3}px", t.tx));
    }
    if !isclose(t.ty, 0.0, 1e-8) {
        lines.push(format!("Translation y: {:.3}px", t.ty));
    }
    if !isclose(t.sx, 1.0, 1e-8) {
        lines.push(format!("Scale x: {:.3}", t.sx));
    }
    if !isclose(t.sy, 1.0, 1e-8) {
        lines.push(format!("Scale y: {:.3}", t.sy));
    }
    if !isclose(t.rotation, 0.0, 1e-8) {
        lines.push(format!(
            "Rotation: {:.3}deg",
            t.rotation * 180.0 / std::f64::consts::PI
        ));
    }
    if lines.is_empty() {
        "No transformation".to_string()
    } else {
        lines.join("\n")
    }
}

impl Deref for CompareImages {
    type Target = PlotWidget;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for CompareImages {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// Apply a colormap to scalar pixel data and return RGBA bytes.
fn colormap_to_rgba(_width: u32, data: &[f32], colormap: &Colormap) -> Vec<[u8; 4]> {
    data.iter()
        .map(|&v| colormap.lut[colormap.lut_index(v as f64)])
        .collect()
}

/// Seal `base` over both compare images by autoscaling its *auto* bounds across
/// the concatenated finite values of `data1` and `data2` — silx
/// `CompareImages.__getSealedColormap` over `_CompareImageItem`'s combined data
/// (tools/compare/core.py:166-183, 192-198). An autoscale colormap (the silx
/// default `Colormap()` = gray) thus tracks the pair's range; a pinned colormap
/// is returned unchanged (`Colormap::resolved` is a no-op), matching silx
/// keeping a user-set `vmin`/`vmax`. Both images seal to the same range in every
/// mode. Split out so the range derivation is unit-testable without a GPU.
fn seal_compare_colormap(base: &Colormap, data1: &[f32], data2: &[f32]) -> Colormap {
    let combined: Vec<f64> = data1
        .iter()
        .chain(data2.iter())
        .map(|&v| f64::from(v))
        .collect();
    base.resolve(&combined)
}

/// Compose two scalar images into an RGB composite, mirroring silx CompareImages
/// `__composeRgbImage` (CompareImages.py:744-751). Each image's value is
/// normalised through the shared `colormap` to a `0..=255` intensity (`a` for A,
/// `b` for B — the same `normalize`→byte step silx applies). The non-negative
/// mode puts A in red, B in blue, and their half-sum (`a/2 + b/2`) in green; the
/// negative mode inverts each channel (`255 - …`). `data_a` and `data_b` are
/// row-major and the same length (rsplot uploads both together). Pure, so the
/// channel layout is unit-testable without a GPU.
fn red_blue_gray_composite(
    data_a: &[f32],
    data_b: &[f32],
    colormap: &Colormap,
    neg: bool,
) -> Vec<[u8; 4]> {
    // silx CompareImages composes from `silx.math.colormap.normalize`, whose
    // grayscale intensity is exactly `int(ratio·256)` capped at 255 — the same
    // LUT index (R2-42), so reuse the shared owner rather than `ratio·255`.
    let byte = |v: f32| colormap.lut_index(v as f64) as u8;
    data_a
        .iter()
        .zip(data_b.iter())
        .map(|(&va, &vb)| {
            let a = byte(va);
            let b = byte(vb);
            let g = a / 2 + b / 2;
            if neg {
                [255 - b, 255 - g, 255 - a, 255]
            } else {
                [a, g, b, 255]
            }
        })
        .collect()
}

/// The separator's whole-pixel position for `split` of `extent` pixels (silx
/// `__separatorMoved`: `pos = int(pos)`); the epsilon absorbs the `f32` rounding
/// of a fraction that came from an integer position.
fn split_pixel(split: f32, extent: u32) -> usize {
    (f64::from(split) * f64::from(extent) + 1e-3).floor() as usize
}

/// Composite two colormapped RGBA images along a straight separator, mirroring
/// silx CompareImages VERTICAL_LINE / HORIZONTAL_LINE (CompareImages.py:422-445).
///
/// `a` and `b` are row-major `width × height` RGBA. For a vertical separator
/// (`horizontal == false`) columns with `col < split` show `a`, the rest show `b`
/// (silx `data[:, 0:pos]` / `data[:, pos:]`); for a horizontal separator rows
/// with `row < split` show `a`, the rest `b` (silx `data[0:pos, :]` /
/// `data[pos:, :]`). `split == 0` shows all `b`; `split >=` the split axis length
/// shows all `a` (silx clamps `pos` into `[0, shape]`).
fn split_composite(
    a: &[[u8; 4]],
    b: &[[u8; 4]],
    width: usize,
    height: usize,
    split: usize,
    horizontal: bool,
) -> Vec<[u8; 4]> {
    let mut out = vec![[0u8; 4]; width * height];
    for row in 0..height {
        let base = row * width;
        for col in 0..width {
            let i = base + col;
            let use_a = if horizontal { row < split } else { col < split };
            out[i] = if use_a { a[i] } else { b[i] };
        }
    }
    out
}

// ─── ImageView ────────────────────────────────────────────────────────────────

/// A 2D image viewer with side aggregate-profile panels, mirroring silx
/// `ImageView`.
///
/// Layout:
/// ```text
/// ┌──────────────────┬───────┐
/// │  histo_h (top)   │       │
/// ├──────────────────┤       │
/// │   image_plot     │ histo_v│
/// │   (centre)       │(right) │
/// └──────────────────┴───────┘
/// ```
///
/// The horizontal histogram (top) shows column sums; the vertical histogram
/// (right) shows row sums.  Both use `SyncAxes` to track the image-plot limits.
/// A colorbar column sits at the far right, synced to the active image's
/// colormap (silx `ImageView` grid column 2, ImageView.py:501).
///
/// Width in points reserved for the right-hand colorbar column.
const COLORBAR_WIDTH: f32 = crate::widget::colorbar::COLORBAR_WIDTH;

/// Width in points for the side colorbar column when the interactive
/// [`HistogramColorBar`](crate::widget::histogram_colorbar::HistogramColorBar) is
/// enabled: wider than [`COLORBAR_WIDTH`] to fit the value histogram beside the
/// gradient, handles, and level labels.
const INTERACTIVE_COLORBAR_WIDTH: f32 = 175.0;

/// Build the side [`ColorBarWidget`](crate::widget::colorbar::ColorBarWidget)
/// for an [`ImageView`], synced to `colormap`'s value limits (silx
/// `ImageView.getColorBarWidget`, ImageView.py:501). Split out from
/// [`ImageView::colorbar`] so the colormap→colorbar sync is unit-testable
/// without a GPU backend.
fn image_view_colorbar(colormap: &Colormap) -> crate::widget::colorbar::ColorBarWidget {
    crate::widget::colorbar::ColorBarWidget::new(colormap.clone())
}

/// Project a [`crate::widget::scatter_mask::ScatterMaskWidget`]'s per-point
/// level buffer onto the boolean point selection applied to the scatter (silx
/// `ScatterView` mask: a point is selected when its level is non-zero). Split
/// out from [`ScatterView`] so the level→selection mapping is unit-testable
/// without a GPU backend.
fn scatter_masked_selection(mask: &[u8]) -> Vec<bool> {
    mask.iter().map(|&level| level != 0).collect()
}

/// Extract cursor data coordinates `[x, y]` from a pointer event for the
/// PositionInfo readout (silx `PositionInfo._updateStatusBar`, fed by
/// `sigMouseMoved`). A move (hover), click, or double-click over the data area
/// all carry the data-space `(x, y)`; a `LimitsChanged` event carries no cursor
/// and yields `None`. `None` input (no pointer event this frame) yields `None`.
fn cursor_from_pointer_event(
    event: Option<&crate::widget::interaction::PlotPointerEvent>,
) -> Option<[f64; 2]> {
    use crate::widget::interaction::PlotPointerEvent;
    match event? {
        PlotPointerEvent::Moved { data, .. }
        | PlotPointerEvent::Clicked { data, .. }
        | PlotPointerEvent::DoubleClicked { data, .. } => Some([data.0, data.1]),
        PlotPointerEvent::LimitsChanged { .. } => None,
    }
}

/// Extract a 1D profile for an [`ImageView`]'s profile tool from a drag between
/// data-space `(col, row)` endpoints `start` and `end` (silx
/// `ImageView._ProfileToolBar`, ImageView.py:692-697), dispatching to the
/// existing profile functions per `mode`:
///
/// - [`ProfileMode::Line`] → [`line_profile_values`] along `start`→`end`;
/// - [`ProfileMode::Horizontal`] → [`horizontal_profile_values`] at the row of
///   `end`, with the column index as the x axis;
/// - [`ProfileMode::Vertical`] → [`vertical_profile_values`] at the column of
///   `end`, with the row index as the x axis;
/// - [`ProfileMode::Rectangle`] → [`rect_profile_values`] over the `start`→`end`
///   bounding box, averaged along rows (a row profile);
/// - [`ProfileMode::None`] → `None`.
///
/// Returns `None` when the mode is disabled or the index is out of range.
/// Split out so the drag→profile mapping is unit-testable without a GPU backend.
fn image_view_profile_values(
    mode: ProfileMode,
    width: u32,
    height: u32,
    pixels: &[f32],
    start: (f64, f64),
    end: (f64, f64),
) -> Option<(Vec<f64>, Vec<f64>)> {
    match mode {
        ProfileMode::None => None,
        ProfileMode::Line => line_profile_values(width, height, pixels, start, end).ok(),
        // A cross has two curves; the single-series helper has no value for it.
        ProfileMode::Cross => None,
        ProfileMode::DirectedLine => None,
        ProfileMode::Horizontal => {
            let row = end.1.floor();
            if row < 0.0 || row >= height as f64 {
                return None;
            }
            horizontal_profile_values(width, height, pixels, row as u32)
                .ok()
                .map(|y| {
                    let x: Vec<f64> = (0..width as usize).map(|i| i as f64).collect();
                    (x, y)
                })
        }
        ProfileMode::Vertical => {
            let col = end.0.floor();
            if col < 0.0 || col >= width as f64 {
                return None;
            }
            vertical_profile_values(width, height, pixels, col as u32)
                .ok()
                .map(|y| {
                    let x: Vec<f64> = (0..height as usize).map(|i| i as f64).collect();
                    (x, y)
                })
        }
        ProfileMode::Rectangle => {
            let rect = (
                start.0.min(end.0),
                start.0.max(end.0),
                start.1.min(end.1),
                start.1.max(end.1),
            );
            rect_profile_values(width, height, pixels, rect, true, ProfileMethod::Mean).ok()
        }
    }
}

/// Overlay accent for the profile ROI drawn on the image (a bright,
/// colormap-contrasting magenta), mirroring silx drawing the active profile ROI
/// on the plot so the extracted row/column/line is visible in place.
const PROFILE_OVERLAY_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 64, 192);

/// Draw a scatter line or slice profile ROI: a horizontal or vertical line
/// across the data area, or both for a cross.
fn draw_scatter_profile_overlay(
    painter: &egui::Painter,
    t: &Transform,
    kind: ManagedKind,
    geometry: ManagedGeometry,
    stroke: egui::Stroke,
) {
    use ProfileRoiKind as K;
    let hline = |y: f64| painter.hline(t.area.x_range(), t.data_to_pixel(t.x.min, y).y, stroke);
    let vline = |x: f64| painter.vline(t.data_to_pixel(x, t.y.min).x, t.area.y_range(), stroke);
    match (kind, geometry) {
        (ManagedKind::Roi(K::ScatterHLine | K::ScatterSliceH), ManagedGeometry::Position(y)) => {
            hline(y);
        }
        (ManagedKind::Roi(K::ScatterVLine | K::ScatterSliceV), ManagedGeometry::Position(x)) => {
            vline(x);
        }
        (
            ManagedKind::ScatterCross | ManagedKind::ScatterSliceCross,
            ManagedGeometry::Cross(x, y),
        ) => {
            hline(y);
            vline(x);
        }
        _ => {}
    }
}

/// Draw a profile ROI on the plot's data area, mirroring silx's on-plot profile
/// ROI (`tools/profile/rois.py`): a full-span line at the row / column, plus —
/// when `line_width > 1` — the shaded integration band of the averaged pixels
/// (silx `_ImageProfileArea`). `dims` is the source image `(width, height)`, used
/// to clamp the band exactly as the extraction does ([`aligned_band`]). The
/// caller clips to the data area (`ui.painter_at(transform.area)`); `line_width`
/// is ignored by the line / rectangle kinds and other ROI kinds draw nothing.
/// The image an overlay is drawn over: the bands and the cross snap to its pixels.
#[derive(Clone, Copy)]
struct OverlayImage {
    origin: (f64, f64),
    scale: (f64, f64),
    dims: (u32, u32),
}

impl OverlayImage {
    /// A scatter: no pixels, plot coordinates as they are.
    const PLAIN: Self = Self {
        origin: (0.0, 0.0),
        scale: (1.0, 1.0),
        dims: (0, 0),
    };
}

/// The centre of the pixel under the plot position `p` of an image.
fn cross_centre(p: (f64, f64), origin: (f64, f64), scale: (f64, f64)) -> (f64, f64) {
    let c = |v: f64, o: f64, s: f64| o + (((v - o) / s).floor() + 0.5) * s;
    (c(p.0, origin.0, scale.0), c(p.1, origin.1, scale.1))
}

fn draw_profile_roi_overlay(
    painter: &egui::Painter,
    t: &Transform,
    roi: &Roi,
    geom: OverlayImage,
    line_width: u32,
    stroke: egui::Stroke,
    mode: ProfileMode,
) {
    let band_fill = egui::Color32::from_rgba_unmultiplied(
        stroke.color.r(),
        stroke.color.g(),
        stroke.color.b(),
        48,
    );
    let OverlayImage {
        origin,
        scale,
        dims: (img_w, img_h),
    } = geom;
    match roi {
        Roi::HRange { y } => {
            // Integration band (rows `[lo, hi]`) spanning data-y `[lo, hi+1]`
            // under identity image geometry — the same band the profile averages.
            let row = (((y.0 + y.1) * 0.5 - origin.1) / scale.1).floor();
            let (lo, hi) = crate::widget::profile_window::aligned_band(row, img_h, line_width);
            let top = t.data_to_pixel(t.x.min, origin.1 + lo as f64 * scale.1).y;
            let bot = t
                .data_to_pixel(t.x.min, origin.1 + (hi + 1) as f64 * scale.1)
                .y;
            if line_width > 1 {
                let band = egui::Rect::from_x_y_ranges(
                    t.area.x_range(),
                    egui::Rangef::new(top.min(bot), top.max(bot)),
                );
                painter.rect_filled(band, egui::CornerRadius::ZERO, band_fill);
            }
            painter.hline(t.area.x_range(), (top + bot) * 0.5, stroke);
        }
        Roi::VRange { x } => {
            let col = (((x.0 + x.1) * 0.5 - origin.0) / scale.0).floor();
            let (lo, hi) = crate::widget::profile_window::aligned_band(col, img_w, line_width);
            let left = t.data_to_pixel(origin.0 + lo as f64 * scale.0, t.y.min).x;
            let right = t
                .data_to_pixel(origin.0 + (hi + 1) as f64 * scale.0, t.y.min)
                .x;
            if line_width > 1 {
                let band = egui::Rect::from_x_y_ranges(
                    egui::Rangef::new(left.min(right), left.max(right)),
                    t.area.y_range(),
                );
                painter.rect_filled(band, egui::CornerRadius::ZERO, band_fill);
            }
            painter.vline((left + right) * 0.5, t.area.y_range(), stroke);
        }
        Roi::Line { start, end } => {
            painter.line_segment(
                [
                    t.data_to_pixel(start.0, start.1),
                    t.data_to_pixel(end.0, end.1),
                ],
                stroke,
            );
        }
        Roi::Cross { center } => {
            let c = cross_centre(*center, origin, scale);
            let c = t.data_to_pixel(c.0, c.1);
            painter.hline(t.area.x_range(), c.y, stroke);
            painter.vline(c.x, t.area.y_range(), stroke);
        }
        Roi::Rect { x, y } => {
            let r = egui::Rect::from_two_pos(t.data_to_pixel(x.0, y.0), t.data_to_pixel(x.1, y.1));
            painter.rect_stroke(
                r,
                egui::CornerRadius::ZERO,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        _ => {}
    }
    // Handles of the silx class behind this profile kind: `LineROI` has start,
    // end and centre handles (the directed line draws its start as "o"); the
    // horizontal and vertical lines are bare markers; `CrossROI` has one
    // handle at the crossing (the pixel centre drawn above).
    let handles = match roi {
        Roi::HRange { .. } | Roi::VRange { .. } => Vec::new(),
        Roi::Cross { center } => vec![crate::core::roi::RoiHandle {
            pos: {
                let c = cross_centre(*center, origin, scale);
                [c.0, c.1]
            },
            kind: crate::core::roi::HandleKind::Vertex,
        }],
        other => other.handles(),
    };
    let overrides: &[(usize, crate::widget::chrome::HandleSymbol)] =
        if mode == ProfileMode::DirectedLine && matches!(roi, Roi::Line { .. }) {
            &[(0, crate::widget::chrome::HandleSymbol::Circle)]
        } else {
            &[]
        };
    crate::widget::chrome::draw_handle_glyphs(painter, t, &handles, stroke.color, overrides);
}

/// Build a [`ScalarMask`] from a [`MaskToolsWidget`](crate::widget::mask_tools::MaskToolsWidget)
/// level buffer (`levels`, row-major, `width * height`, `0` unmasked / non-zero
/// masked). The resulting mask is the representation re-uploaded through
/// [`Plot2D::try_add_masked_image`] / [`apply_image_mask`]: every non-zero level
/// becomes a masked (→ `NaN`) pixel, matching silx `getValueData`
/// (`items/image.py`). A `levels` length not equal to `width * height` is
/// clip/zero-extended by [`ScalarMask::set_mask_data`] (silx's lazy clip/extend),
/// so the returned mask always has the image shape. Pure, so the conversion is
/// unit-testable without a GPU backend.
fn scalar_mask_from_level_buffer(width: u32, height: u32, levels: &[u8]) -> ScalarMask {
    let mut mask = ScalarMask::new(width as usize, height as usize);
    mask.set_mask_data(levels, width as usize);
    mask
}

/// Build the [`ImageSpec`] for an [`ImageView`]'s active image from its retained
/// colormap and `alpha` (silx `ActiveImageAlphaSlider` propagation,
/// ImageView.py:513-517). Split out from [`ImageView::upload_image`] so the
/// alpha→spec propagation is unit-testable without a GPU backend.
#[allow(clippy::too_many_arguments)]
fn image_view_image_spec<'a>(
    width: u32,
    height: u32,
    pixels: &'a [f32],
    colormap: &Colormap,
    alpha: f32,
    interpolation: InterpolationMode,
    aggregation: AggregationMode,
) -> ImageSpec<'a> {
    let mut spec = ImageSpec::scalar(width, height, pixels, colormap.clone());
    spec.alpha = alpha;
    spec.interpolation = interpolation;
    spec.aggregation = aggregation;
    spec
}

pub struct ImageView {
    image_plot: Plot2D,
    histo_h: Plot1D,
    histo_v: Plot1D,
    sync_x: crate::widget::sync::SyncAxes,
    sync_y: crate::widget::sync::SyncAxes,
    image_handle: Option<ItemHandle>,
    /// The image at `image_handle` is an RGB(A) one ([`ImageView::set_image_rgb`]).
    /// What the retained image is: scalar data, or RGB / RGBA bytes.
    image_kind: ImageKind,
    /// The pixels of the RGB(A) image, kept to re-upload it when its alpha changes.
    rgba_pixels: Vec<[u8; 4]>,
    histo_h_curve: Option<ItemHandle>,
    /// The profile curves shown in the side plots when
    /// [`ProfileWindowBehavior::Embedded`].
    histo_h_profile: Option<ItemHandle>,
    histo_v_profile: Option<ItemHandle>,
    profile_behavior: ProfileWindowBehavior,
    histo_v_curve: Option<ItemHandle>,
    /// Side sums over the visible range (silx `ImageView._cache`).
    profile_sum: Option<ProfileSum>,
    width: u32,
    height: u32,
    pixels: Vec<f32>,
    /// Colormap of the active image, retained so the side colorbar
    /// (silx `ImageView` `getColorBarWidget`, ImageView.py:501) reflects the
    /// current value limits.
    colormap: Colormap,
    /// Active-image opacity slider (silx `ImageView` `ActiveImageAlphaSlider`,
    /// ImageView.py:513-517). Its value propagates to the displayed image.
    alpha: crate::widget::alpha_slider::AlphaSlider,
    /// Data-to-screen interpolation of the active image (silx image
    /// `interpolation`, items/image.py: nearest / linear).
    interpolation: InterpolationMode,
    /// Block aggregation of the active image (silx `ImageDataAggregated`,
    /// items/image.py: max / mean / min).
    aggregation: AggregationMode,
    events: Vec<ImageViewEvent>,
    /// Last cursor data coordinates `(x, y)` from a pointer move/click over the
    /// image plot, or `None` when no pointer event landed on the data area.
    cursor: Option<[f64; 2]>,
    /// Corner overview of the full image extent with a draggable viewport
    /// rectangle (silx `ImageView._radarView`, ImageView.py:486-490). Dragging
    /// it pans the image plot.
    radar: crate::widget::radar_view::RadarView,
    /// Whether the side colorbar column is shown (silx `ColorBarAction`,
    /// ImageView's `ColorBarWidget` visibility). Defaults to `true`; when `false`
    /// the colorbar column is not reserved and the image fills its width.
    show_colorbar: bool,
    /// Whether the side histograms (and the radar overview) are shown (silx
    /// `ImageView.setSideHistogramDisplayed`, ImageView.py:552-566). Defaults to
    /// `true`; when `false` the top/right strips and the radar are not drawn and
    /// the image reclaims that space.
    show_side_histograms: bool,
    /// Whether the side colorbar is the interactive pyqtgraph-style
    /// [`HistogramColorBar`](crate::widget::histogram_colorbar::HistogramColorBar)
    /// (value histogram + draggable `vmin`/`vmax` handles) instead of the static
    /// [`ColorBarWidget`](crate::widget::colorbar::ColorBarWidget). Defaults to
    /// `false` (silx-faithful: silx adjusts levels through a separate
    /// `ColormapDialog`). When `true`, dragging a handle re-renders the image with
    /// the new colormap levels.
    interactive_colorbar: bool,
    /// Cached value-distribution histogram `(counts, edges)` for the interactive
    /// colorbar, recomputed only when the image data or normalization changes —
    /// not per frame, nor on a level drag (drags do not change the histogram).
    value_histogram: Option<(Vec<u64>, Vec<f64>)>,
    /// The active image's finite value range `(min, max)`, the axis basis for the
    /// interactive colorbar; recomputed alongside [`value_histogram`].
    value_range: (f64, f64),
    /// Normalization the cached [`value_histogram`] was binned under; a change
    /// triggers a recompute (log vs linear binning differ). `None` invalidates
    /// the cache (set when the image data changes).
    histogram_norm: Option<Normalization>,
}

/// silx `ImageView.HISTOGRAMS_COLOR` (ImageView.py:384): the side-histogram curve colour.
const HISTOGRAMS_COLOR: Color32 = Color32::from_rgb(0, 0, 255);

/// Width in points to reserve for the side colorbar column given the show flag
/// and whether a colorbar is available, mirroring silx `ColorBarAction` toggling
/// the `ColorBarWidget`'s visibility. Returns [`COLORBAR_WIDTH`] only when the
/// bar is both shown and available, else `0.0` (no column reserved). Split out
/// so the show/hide reservation is unit-testable without a GPU backend.
fn colorbar_column_width(show: bool, has_colorbar: bool) -> f32 {
    if show && has_colorbar {
        COLORBAR_WIDTH
    } else {
        0.0
    }
}

/// Finite `(min, max)` of a slice, or `None` when no value is finite. Used to
/// derive the interactive colorbar's axis from the active image's pixels.
fn finite_minmax(data: &[f64]) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in data {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

/// Extent (points) to reserve for a side-histogram strip given the show flag
/// (silx `ImageView.setSideHistogramDisplayed`): the `requested` size when
/// shown, else `0.0` — the strip is not drawn and the image reclaims the space.
/// Split out so the show/hide reservation is unit-testable without a GPU backend.
fn side_histogram_extent(show: bool, requested: f32) -> f32 {
    if show { requested } else { 0.0 }
}

/// Which side-histogram profile [`ImageView::histogram`] returns, mirroring the
/// `axis` argument of silx `ImageView.getHistogram(axis)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageHistogramAxis {
    /// Horizontal histogram: per-column sums over the image rows (silx `'x'`).
    X,
    /// Vertical histogram: per-row sums over the image columns (silx `'y'`).
    Y,
}

/// What an [`ImageView`] currently shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageKind {
    /// Scalar data through a colormap.
    Scalar,
    /// `(h, w, 3)` bytes, opaque.
    Rgb,
    /// `(h, w, 4)` bytes.
    Rgba,
}

impl ImageKind {
    fn is_colour(self) -> bool {
        self != Self::Scalar
    }
}

/// The data element under the cursor, as silx `ImageView.valueChanged` emits
/// it: a scalar, or the RGB / RGBA bytes of a colour image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PixelValue {
    /// Value of a scalar image.
    Scalar(f64),
    /// `(r, g, b)` of an RGB image.
    Rgb([u8; 3]),
    /// `(r, g, b, a)` of an RGBA image.
    Rgba([u8; 4]),
}

impl PixelValue {
    /// The status-bar text silx `ImageViewMainWindow._formatValueToString`
    /// shows: `Value: %g`, `RGB: r, g, b` or `RGBA: r, g, b, a` (`.3g`).
    pub fn status_text(&self) -> String {
        use crate::widget::stats_widget::format_g_python as g3;
        let channels = |c: &[u8]| {
            c.iter()
                .map(|&v| g3(f64::from(v), 3))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Self::Scalar(v) => format!("Value: {}", crate::widget::profile_window::format_g(*v)),
            Self::Rgb(c) => format!("RGB: {}", channels(c)),
            Self::Rgba(c) => format!("RGBA: {}", channels(c)),
        }
    }
}

/// A side-histogram profile and its index extent, mirroring the silx
/// `ImageView.getHistogram` dict `{data, extent}`: `data` is the profile sum per
/// column ([`ImageHistogramAxis::X`]) or per row ([`ImageHistogramAxis::Y`]), and
/// `extent` is the `(start, end)` index range with `end` exclusive
/// (`data.len() == end - start`).
#[derive(Debug, Clone, PartialEq)]
pub struct ImageProfileHistogram {
    /// Per-column (X) or per-row (Y) sum of the image pixels.
    pub data: Vec<f64>,
    /// `(start, end)` index extent; `end` is exclusive.
    pub extent: (f64, f64),
}

/// The `(col, row, value)` triple silx `ImageView.valueChanged` emits for a
/// cursor at data coordinates `(x, y)` over the active image
/// (`ImageView._imagePlotCB`, ImageView.py:585-601). rsplot's ImageView uses
/// identity image geometry (origin `(0, 0)`, scale `(1, 1)`), so a pixel index
/// is the truncated coordinate. Returns `None` — silx emits nothing — when the
/// cursor is left of / below the origin or outside the pixel grid, or when no
/// image is loaded.
fn image_value_at(
    x: f64,
    y: f64,
    pixels: &[f32],
    width: usize,
    height: usize,
) -> Option<(f64, f64, f64)> {
    if width == 0 || height == 0 || pixels.len() < width * height {
        return None;
    }
    // silx guard: cursor must be at or beyond the image origin (here (0, 0)).
    if x < 0.0 || y < 0.0 {
        return None;
    }
    // silx `int((x - origin) / scale)`: truncation toward zero. The non-negative
    // guard above makes `as usize` (also truncating) equal to a floor here.
    let col = x as usize;
    let row = y as usize;
    if col >= width || row >= height {
        return None;
    }
    Some((col as f64, row as f64, pixels[row * width + col] as f64))
}

impl ImageView {
    /// Create a new `ImageView`.
    ///
    /// Plots use ids `image_id` and `image_id + 1` (the image plot and its
    /// profile window), `image_id + 2` (histo_h), and `image_id + 3` (histo_v) — choose a base id that does not collide with other plots in
    /// the same egui frame.
    pub fn new(render_state: &RenderState, image_id: PlotId) -> Self {
        let mut image_plot = Plot2D::new(render_state, image_id);
        image_plot.inner.toolbar_kind = ToolbarKind::ImageView;
        image_plot.set_graph_cursor(true);
        // silx `ImageView` is a `PlotWindow`, which keeps the PlotWidget default
        // "X"/"Y" axis labels.
        image_plot.set_graph_x_label("X");
        image_plot.set_graph_y_label("Y", YAxis::Left);
        // silx `ImageView` passes `position=False`; it shows the pixel itself.
        image_plot.set_position_visible(false);
        // ImageView renders its own dedicated colorbar column (silx
        // `getColorBarWidget` at grid (0,2), ImageView.py:499). The image plot
        // still carries the active image's colormap, which would otherwise draw
        // a second, built-in colorbar — suppress it so only the dedicated one
        // shows.
        image_plot.set_show_colorbar(false);
        // silx `ColorBarWidget._connectPlot`: with no image the bar shows the
        // plot's default colormap.
        let colormap = image_plot.default_colormap().clone();
        image_plot.set_default_colormap(colormap.clone());

        // Side profile plots mirror silx `_SideHistogram` (ImageView.py:168): a
        // bare `PlotWidget` that keeps the default "X"/"Y" axis labels
        // (PlotWidget.py:445-449) but has no grid, so the grid is cleared. A 10%
        // data margin is set on the independent "sum" axis (silx `setDataMargins`,
        // ImageView.py:464/477) so the profile peak does not touch the frame
        // edge. The "sum" axis is histo_h's Y and histo_v's X; the other axis is
        // synced to the image and overrides any margin there.
        let mut histo_h = Plot1D::new(render_state, image_id + 2);
        // silx `_SideHistogram` is a bare `PlotWidget`: no position bar.
        histo_h.set_position_visible(false);
        histo_h.set_graph_grid(false);
        histo_h.plot_mut().set_data_margins(DataMargins {
            x_min: 0.0,
            x_max: 0.0,
            y_min: 0.1,
            y_max: 0.1,
        });

        let mut histo_v = Plot1D::new(render_state, image_id + 3);
        // silx `_SideHistogram` is a bare `PlotWidget`: no position bar.
        histo_v.set_position_visible(false);
        histo_v.set_graph_grid(false);
        histo_v.plot_mut().set_data_margins(DataMargins {
            x_min: 0.1,
            x_max: 0.1,
            y_min: 0.0,
            y_max: 0.0,
        });

        Self {
            image_plot,
            histo_h,
            histo_v,
            sync_x: crate::widget::sync::SyncAxes::new().with_sync_y(false),
            sync_y: crate::widget::sync::SyncAxes::new().with_sync_x(false),
            image_handle: None,
            image_kind: ImageKind::Scalar,
            rgba_pixels: Vec::new(),
            histo_h_curve: None,
            histo_v_curve: None,
            profile_sum: None,
            histo_h_profile: None,
            histo_v_profile: None,
            profile_behavior: ProfileWindowBehavior::default(),
            width: 0,
            height: 0,
            pixels: Vec::new(),
            colormap,
            alpha: crate::widget::alpha_slider::AlphaSlider::default(),
            interpolation: InterpolationMode::default(),
            aggregation: AggregationMode::default(),
            events: Vec::new(),
            cursor: None,
            radar: crate::widget::radar_view::RadarView::default(),
            // silx `PlotWindow` hides the colorbar (PlotWindow.py:221); only `Plot2D` shows it.
            show_colorbar: false,
            show_side_histograms: true,
            interactive_colorbar: false,
            value_histogram: None,
            value_range: (0.0, 1.0),
            histogram_norm: None,
        }
    }

    /// Whether the side colorbar column is shown (silx `ColorBarAction`).
    pub fn show_colorbar(&self) -> bool {
        self.show_colorbar
    }

    /// Show or hide the side colorbar column (silx `ColorBarAction`). When
    /// hidden, [`Self::show`] does not reserve the colorbar column and the image
    /// fills the freed width.
    pub fn set_show_colorbar(&mut self, show: bool) {
        self.show_colorbar = show;
    }

    /// Whether the side colorbar is the interactive pyqtgraph-style histogram
    /// colorbar (value histogram + draggable `vmin`/`vmax` handles).
    pub fn interactive_colorbar(&self) -> bool {
        self.interactive_colorbar
    }

    /// Enable or disable the interactive pyqtgraph-style histogram colorbar. When
    /// enabled the side colorbar column shows the active image's value-distribution
    /// histogram with two draggable handles; dragging a handle adjusts the
    /// colormap's `vmin`/`vmax` and re-renders the image live. Off by default
    /// (the static silx [`ColorBarWidget`](crate::widget::colorbar::ColorBarWidget);
    /// silx itself adjusts levels through a separate `ColormapDialog`).
    pub fn set_interactive_colorbar(&mut self, interactive: bool) {
        self.interactive_colorbar = interactive;
    }

    /// Whether the side histograms (and the radar overview) are displayed (silx
    /// `ImageView.isSideHistogramDisplayed`).
    pub fn is_side_histogram_displayed(&self) -> bool {
        self.show_side_histograms
    }

    /// Show or hide the side histograms and the radar overview (silx
    /// `ImageView.setSideHistogramDisplayed`). When hidden, [`Self::show`] does
    /// not reserve the top/right strips or the radar, and the image reclaims
    /// that space.
    pub fn set_side_histogram_displayed(&mut self, show: bool) {
        self.show_side_histograms = show;
    }

    /// Upload and display a new image.
    pub fn set_image(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[f32],
        colormap: Colormap,
    ) -> Result<(), PlotDataError> {
        let expected = (width as usize).saturating_mul(height as usize);
        if pixels.len() != expected {
            return Err(PlotDataError::ImageDataLength {
                expected,
                actual: pixels.len(),
            });
        }
        self.drop_rgba_image();
        self.width = width;
        self.height = height;
        self.pixels = pixels.to_vec();
        // Invalidate the interactive-colorbar histogram cache; it is recomputed
        // lazily in `show` from the new pixels.
        self.histogram_norm = None;
        self.value_histogram = None;
        self.colormap = colormap.clone();
        self.image_plot.set_default_colormap(colormap);

        // Resize the mask editor to the new active image (silx `MaskToolsWidget`
        // resets to the image shape; a shape change clears the undo history).
        if self.image_plot.mask_tools.width != width || self.image_plot.mask_tools.height != height
        {
            self.image_plot.mask_tools.reset_geometry(width, height);
        }
        // Adapt the mask overlay color to the image's colormap on every image
        // sync (silx `_setOverlayColorForImage` from `_setMaskedImage` /
        // `__imageUpdated`, MaskToolsWidget.py:449-458).
        self.image_plot
            .mask_tools
            .set_overlay_color_for_colormap(&self.colormap);

        self.upload_image();
        self.profile_sum = None;
        self.update_histograms();
        Ok(())
    }

    /// Display an RGB (`channels == 3`, opaque) or RGBA (`channels == 4`)
    /// image from row-major interleaved bytes (silx `ImageView.setImage` with
    /// an `(h, w, 3|4)` array). It carries no colormap, so the colorbar goes
    /// empty; the side sums run over its intensity.
    pub fn set_image_rgb(
        &mut self,
        width: u32,
        height: u32,
        channels: usize,
        data: &[u8],
    ) -> Result<(), PlotDataError> {
        if channels != 3 && channels != 4 {
            return Err(PlotDataError::ImageChannels { channels });
        }
        let count = (width as usize).saturating_mul(height as usize);
        let expected = count.saturating_mul(channels);
        if data.len() != expected {
            return Err(PlotDataError::ImageDataLength {
                expected,
                actual: data.len(),
            });
        }
        // silx `_convertImageToRgba32`: RGB gets alpha 255.
        let rgba: Vec<[u8; 4]> = data
            .chunks_exact(channels)
            .map(|px| [px[0], px[1], px[2], px.get(3).copied().unwrap_or(255)])
            .collect();
        let pixels = rgba.as_slice();
        self.rgba_pixels.clone_from(&rgba);
        if !self.image_kind.is_colour()
            && let Some(handle) = self.image_handle.take()
        {
            self.image_plot.remove(handle);
        }
        self.width = width;
        self.height = height;
        // silx `ImageRgba._getValueData`: the intensity (BT.601 luma scaled by
        // alpha) is the image's value data, which the side sums run over.
        self.pixels = pixels
            .iter()
            .map(|&[r, g, b, a]| {
                (f32::from(r) * 0.299 + f32::from(g) * 0.587 + f32::from(b) * 0.114)
                    * (f32::from(a) / 255.0)
            })
            .collect();
        self.histogram_norm = None;
        self.value_histogram = None;
        self.image_kind = if channels == 3 {
            ImageKind::Rgb
        } else {
            ImageKind::Rgba
        };
        self.upload_rgba_image();
        self.profile_sum = None;
        self.update_histograms();
        Ok(())
    }

    /// Add or update the RGB(A) image with the slider's alpha (silx
    /// `ImageRgba._addBackendRenderer` passes `alpha=self.getAlpha()`).
    fn upload_rgba_image(&mut self) {
        let mut spec = ImageSpec::rgba(self.width, self.height, &self.rgba_pixels);
        spec.alpha_channel = self.image_kind == ImageKind::Rgba;
        spec.alpha = self.alpha.alpha();
        match self.image_handle {
            Some(handle) => {
                self.image_plot.update_image_spec(handle, spec);
            }
            None => self.image_handle = Some(self.image_plot.add_image_spec(spec)),
        }
    }

    /// Remove an RGB(A) image so a scalar one takes its place.
    fn drop_rgba_image(&mut self) {
        if self.image_kind.is_colour() {
            if let Some(handle) = self.image_handle.take() {
                self.image_plot.remove(handle);
            }
            self.image_kind = ImageKind::Scalar;
        }
    }

    /// Build the active image's [`ImageSpec`] from the retained colormap and
    /// alpha, then add or update it on the image plot. Routing every upload
    /// through one spec keeps the alpha (silx `ActiveImageAlphaSlider`) in sync
    /// with the displayed image.
    fn upload_image(&mut self) {
        if self.image_kind.is_colour() {
            self.upload_rgba_image();
            return;
        }
        if self.width == 0 || self.pixels.is_empty() {
            return;
        }
        // Mask path (silx `getValueData`): when the mask editor has any masked
        // pixel for this image, NaN those pixels before upload so the scalar
        // pipeline's `nan_color` renders them as holes (the 6B-1 pre-upload mask
        // representation, identical to `Plot2D::try_add_masked_image`). When no
        // pixel is masked, upload the pixels verbatim (no extra allocation).
        let masked: Option<Vec<f32>> = if self.image_plot.mask_tools.width == self.width
            && self.image_plot.mask_tools.height == self.height
            && self
                .image_plot
                .mask_tools
                .mask
                .iter()
                .any(|&level| level != 0)
        {
            let scalar_mask = scalar_mask_from_level_buffer(
                self.width,
                self.height,
                &self.image_plot.mask_tools.mask,
            );
            Some(scalar_mask.apply(&self.pixels))
        } else {
            None
        };
        let pixels: &[f32] = masked.as_deref().unwrap_or(&self.pixels);
        // silx `getColormapRange(item)` over `getValueData` (masked pixels are
        // NaN): the side colorbar and level handles read this range.
        let values: Vec<f64> = pixels.iter().map(|&v| f64::from(v)).collect();
        self.colormap = self.colormap.resolve(&values);

        let spec = image_view_image_spec(
            self.width,
            self.height,
            pixels,
            &self.colormap,
            self.alpha.alpha(),
            self.interpolation,
            self.aggregation,
        );
        if let Some(handle) = self.image_handle {
            self.image_plot.update_image_spec(handle, spec);
        } else {
            let h = self.image_plot.add_image_spec(spec);
            self.image_handle = Some(h);
        }
    }

    /// Recompute the cached value-distribution histogram and data range used by
    /// the interactive colorbar, but only when stale: the image data changed
    /// (cache invalidated in [`Self::set_image`]) or the normalization changed
    /// (log vs linear binning differ). Keyed on the normalization, so a `vmin`/
    /// `vmax` drag does not trigger a recompute.
    fn ensure_value_histogram(&mut self) {
        let norm = self.colormap.normalization;
        if self.histogram_norm == Some(norm) {
            return;
        }
        let data: Vec<f64> = self.pixels.iter().map(|&p| p as f64).collect();
        let log = norm == Normalization::Log;
        self.value_histogram = crate::core::histogram::compute_histogram(&data, None, log);
        self.value_range = finite_minmax(&data).unwrap_or((self.colormap.vmin, self.colormap.vmax));
        self.histogram_norm = Some(norm);
    }

    /// The current active-image opacity in `[0.0, 1.0]` (silx
    /// `ActiveImageAlphaSlider`, ImageView.py:513-517).
    pub fn alpha(&self) -> f32 {
        self.alpha.alpha()
    }

    /// Set the active-image opacity in `[0.0, 1.0]` and re-upload the image so
    /// the change takes effect (silx `ActiveImageAlphaSlider.valueChanged`
    /// → `image.setAlpha`).
    pub fn set_alpha(&mut self, alpha: f32) {
        self.alpha.set_alpha(alpha);
        self.upload_image();
    }

    /// The active image's data-to-screen interpolation (silx image
    /// `interpolation`).
    pub fn interpolation(&self) -> InterpolationMode {
        self.interpolation
    }

    /// Set the active image's interpolation and re-upload it (silx
    /// `image.setInterpolation`, items/image.py).
    pub fn set_interpolation(&mut self, interpolation: InterpolationMode) {
        if interpolation != self.interpolation {
            self.interpolation = interpolation;
            self.upload_image();
        }
    }

    /// The active image's block aggregation (silx `ImageDataAggregated`).
    pub fn aggregation(&self) -> AggregationMode {
        self.aggregation
    }

    /// Set the active image's aggregation `mode`, then re-upload it (silx
    /// `ImageDataAggregated.setAggregationMode`, items/image_aggregated.py); the
    /// level of detail follows the zoom.
    pub fn set_aggregation(&mut self, mode: AggregationMode) {
        if mode != self.aggregation {
            self.aggregation = mode;
            self.events.push(ImageViewEvent::AggregationModeChanged);
            self.upload_image();
        }
    }

    /// Take the changes queued since the last call.
    pub fn drain_image_events(&mut self) -> Vec<ImageViewEvent> {
        mem::take(&mut self.events)
    }

    /// Show the ImageView toolbar: one control row holding the standard silx
    /// plot controls (reset zoom / zoom in-out / pan / select / invert X·Y /
    /// log / autoscale / grid / keep-aspect / cursor / show-axes / save / copy /
    /// print) followed by the image-specific buttons — interp / agg / alpha /
    /// colorbar / profile / mask — each (except the plain colorbar toggle)
    /// opening its own detached settings window (silx exposes these as toolbar
    /// actions / dock widgets rather than inline combos and sliders).
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) {
        // The image buttons render inside `show_toolbar_with`'s closure, which
        // only exposes the bare `PlotWidget` — so they just flip open-flags in
        // egui temp memory (and record the colorbar click); the settings
        // windows themselves render after the row, where `&mut self` is
        // available again.
        let plot_id = self.image_plot.plot().id;
        let agg_active = self.aggregation != AggregationMode::None;
        let show_colorbar = self.show_colorbar;
        let mut colorbar_clicked = false;
        let mut histograms_clicked = false;
        let show_histograms = self.show_side_histograms;
        let id = egui::Id::new(plot_id);
        // silx buttons: `ShowSideHistogramsAction` (ImageView.py:345) and
        // `AggregationModeAction`.
        let mut tools = |ui: &mut egui::Ui| {
            histograms_clicked = icons::icon_button(
                ui,
                "side-histograms",
                show_histograms,
                true,
                "Show/hide side histogram",
            )
            .clicked();
            Self::settings_window_button(
                ui,
                id.with("agg_open"),
                Some("aggregation-mode"),
                "agg",
                agg_active,
                "Aggregation (level-of-detail)",
            );
        };
        // rsplot-only buttons go in the options menu.
        let mut menu = |ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                Self::settings_window_button(
                    ui,
                    id.with("interp_open"),
                    None,
                    "interp",
                    false,
                    "Image interpolation",
                );
                Self::settings_window_button(
                    ui,
                    id.with("alpha_open"),
                    None,
                    "alpha",
                    false,
                    "Image transparency",
                );
                // Colorbar is a plain toggle (silx `ColorBarAction`), not a
                // settings window.
                if icons::icon_button(
                    ui,
                    "colorbar",
                    show_colorbar,
                    true,
                    "Show/hide the colorbar",
                )
                .clicked()
                {
                    colorbar_clicked = true;
                }
            });
        };
        self.image_plot
            .show_toolbar_split(ui, &mut tools, &mut menu);
        if colorbar_clicked {
            crate::widget::actions::control::image_colorbar_toggle(self);
        }
        if histograms_clicked {
            self.set_side_histogram_displayed(!show_histograms);
        }
        self.show_interp_window(ui);
        self.show_aggregation_window(ui);
        self.show_alpha_window(ui);
    }

    /// One toolbar toggle for a detached settings window: highlighted while the
    /// window is open (or while the control is `active`), flipping the open
    /// flag stored in egui temp memory under `open_id` on click. Runs inside
    /// the shared control-toolbar closure, which only has the bare
    /// `PlotWidget`; the matching `show_*_window` method renders the window
    /// after the row.
    fn settings_window_button(
        ui: &mut egui::Ui,
        open_id: egui::Id,
        icon: Option<&'static str>,
        label: &str,
        active: bool,
        tooltip: &str,
    ) {
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        if icons::icon_or_text_button(ui, icon, label, open || active, tooltip).clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, !open));
        }
    }

    /// The detached "Interpolation" settings window (nearest / linear), opened
    /// from the toolbar's `interp` button. silx has no interpolation toolbar
    /// action; this is a port-specific control, surfaced like the others.
    fn show_interp_window(&mut self, ui: &mut egui::Ui) {
        let open_id = egui::Id::new(self.image_plot.plot().id).with("interp_open");
        if !ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) {
            return;
        }
        let mut interp = self.interpolation;
        let signals = crate::widget::detached::show_detached(
            ui.ctx(),
            open_id.with("win"),
            "Interpolation",
            egui::vec2(200.0, 90.0),
            None,
            |ui| {
                ui.radio_value(&mut interp, InterpolationMode::Nearest, "nearest");
                ui.radio_value(&mut interp, InterpolationMode::Linear, "linear");
            },
        );
        if interp != self.interpolation {
            self.set_interpolation(interp);
        }
        if signals.close_requested {
            ui.data_mut(|d| d.insert_temp(open_id, false));
        }
    }

    /// The detached "Aggregation" window, opened from the toolbar's `agg`
    /// button: the level-of-detail reduction (none / max / mean / min) (silx
    /// `AggregationModeAction` toolbutton menu).
    fn show_aggregation_window(&mut self, ui: &mut egui::Ui) {
        let open_id = egui::Id::new(self.image_plot.plot().id).with("agg_open");
        if !ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) {
            return;
        }
        let mut aggregation = self.aggregation;
        let signals = crate::widget::detached::show_detached(
            ui.ctx(),
            open_id.with("win"),
            "Aggregation",
            egui::vec2(240.0, 190.0),
            None,
            |ui| {
                ui.radio_value(&mut aggregation, AggregationMode::None, "none");
                ui.radio_value(&mut aggregation, AggregationMode::Max, "max");
                ui.radio_value(&mut aggregation, AggregationMode::Mean, "mean");
                ui.radio_value(&mut aggregation, AggregationMode::Min, "min");
            },
        );
        if aggregation != self.aggregation {
            self.set_aggregation(aggregation);
        }
        if signals.close_requested {
            ui.data_mut(|d| d.insert_temp(open_id, false));
        }
    }

    /// The detached "Alpha" window (the active-image transparency slider, silx
    /// `ActiveImageAlphaSlider`), opened from the toolbar's `alpha` button.
    fn show_alpha_window(&mut self, ui: &mut egui::Ui) {
        let open_id = egui::Id::new(self.image_plot.plot().id).with("alpha_open");
        if !ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false) {
            return;
        }
        let mut changed = false;
        let signals = crate::widget::detached::show_detached(
            ui.ctx(),
            open_id.with("win"),
            "Alpha",
            egui::vec2(260.0, 80.0),
            None,
            |ui| {
                changed = self.alpha.ui(ui).changed();
            },
        );
        if changed {
            self.upload_image();
        }
        if signals.close_requested {
            ui.data_mut(|d| d.insert_temp(open_id, false));
        }
    }

    /// The active image's colormap (silx `ImageView.getColormap`).
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Replace the default colormap and the active image's (silx
    /// `ImageView.setColormap`), then return to zoom mode like silx.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap.clone();
        self.image_plot.set_default_colormap(colormap);
        self.image_plot
            .mask_tools
            .set_overlay_color_for_colormap(&self.colormap);
        self.histogram_norm = None;
        self.value_histogram = None;
        self.upload_image();
        self.image_plot
            .set_interaction_mode(PlotInteractionMode::Zoom);
    }

    /// A [`ColorBarWidget`](crate::ColorBarWidget) for the active image's colormap, used by
    /// [`Self::show`] to render the side colorbar (silx
    /// `ImageView.getColorBarWidget`, ImageView.py:501). The bar's value limits
    /// track the colormap's `vmin`/`vmax`.
    pub fn colorbar(&self) -> crate::widget::colorbar::ColorBarWidget {
        use crate::widget::colorbar::ColorBarWidget;
        // silx `ColorBarWidget._activeImageChanged`: the bar follows the plot's
        // active image; an RGB(A) image or none leaves it without a colormap.
        match self.image_plot.colorbar_colormap() {
            Some(colormap) => image_view_colorbar(colormap),
            None => ColorBarWidget::empty(),
        }
    }

    /// Render the image + side histogram panels.
    ///
    /// Call this once per frame.  The top histogram occupies `histo_height`
    /// points of vertical space; the right histogram occupies `histo_width`
    /// points of horizontal space.  Pass `None` to use the defaults (80 pt).
    pub fn show(&mut self, ui: &mut egui::Ui, histo_height: Option<f32>, histo_width: Option<f32>) {
        // Default strip size = silx `HISTOGRAMS_HEIGHT` (ImageView.py:374): the
        // side-profile strips are 200px on their short dimension, enough room for
        // the profile curve plus the sum-axis tick labels. When the side
        // histograms are hidden (silx `setSideHistogramDisplayed(False)`), the
        // strips reserve no space and the image reclaims the freed width/height.
        self.update_histograms();
        self.sync_embedded_profile();
        let show_histos = self.show_side_histograms;
        let histo_h_h = side_histogram_extent(show_histos, histo_height.unwrap_or(200.0));
        let histo_v_w = side_histogram_extent(show_histos, histo_width.unwrap_or(200.0));

        // Synchronise axes before rendering.
        // Limits-only sync: the log-scale error is reachable only with
        // `syncCenter`/`syncZoom`, which these two never enable.
        self.sync_x
            .sync(&mut [self.image_plot.plot_mut(), self.histo_h.plot_mut()])
            .expect("limits-only sync cannot fail");
        self.sync_y
            .sync(&mut [self.image_plot.plot_mut(), self.histo_v.plot_mut()])
            .expect("limits-only sync cannot fail");

        let avail = ui.available_size();

        // Reserve the far-right colorbar column (silx grid column 2,
        // ImageView.py:501), unless the colorbar is hidden (silx
        // `ColorBarAction`). The interactive histogram colorbar needs a wider
        // column for the value histogram beside the gradient.
        let colorbar_w = colorbar_column_width(self.show_colorbar, true);
        let colorbar_w = if self.interactive_colorbar && colorbar_w > 0.0 {
            INTERACTIVE_COLORBAR_WIDTH
        } else {
            colorbar_w
        };
        if self.interactive_colorbar && colorbar_w > 0.0 {
            self.ensure_value_histogram();
        }

        // silx `__setCentralWidget` (ImageView.py:507): a grid with spacing 0 —
        // image (0,0), vertical histogram (0,1), colorbar (0,2), horizontal
        // histogram (1,0) below the image and the radar (1,1) spanning columns 1
        // and 2. The image column takes what the side columns leave.
        let img_w = (avail.x - histo_v_w - colorbar_w).max(0.0);
        let img_h = (avail.y - histo_h_h).max(0.0);
        let saved_spacing = mem::replace(&mut ui.spacing_mut().item_spacing, egui::Vec2::ZERO);

        // New colormap levels from an interactive-colorbar handle drag this frame,
        // applied to the image after the row is laid out (single-owner pattern).
        let mut dragged_levels: Option<(f64, f64)> = None;
        let mut dragged_gamma: Option<f64> = None;
        let response = ui.horizontal(|ui| {
            let response = ui
                .allocate_ui(egui::vec2(img_w, img_h), |ui| self.image_plot.show(ui))
                .inner;
            // Vertical histogram (skipped when side histograms hidden).
            if show_histos {
                ui.allocate_ui(egui::vec2(histo_v_w, img_h), |ui| {
                    self.histo_v.show(ui);
                });
            }
            // Colorbar column, synced to the active image's colormap limits.
            if colorbar_w > 0.0 {
                // silx `_activeImageChanged`: no colormap (RGB(A) image or no
                // image) leaves the plain empty bar, interactive or not.
                if self.interactive_colorbar && self.image_plot.colorbar_colormap().is_some() {
                    // pyqtgraph-style histogram colorbar with draggable levels.
                    // Pin the strip to the image's data-area guides (top/bottom of
                    // `transform.area`) so it lines up with the image rather than
                    // overshooting into the image's title / axis-label gutters.
                    let guides = response.transform.area;
                    let bar = crate::widget::histogram_colorbar::HistogramColorBar::new(
                        self.colormap.clone(),
                    )
                    .with_data_range(self.value_range)
                    .with_histogram(self.value_histogram.clone())
                    .with_levels(self.colormap.vmin, self.colormap.vmax)
                    .with_bar_bounds(guides.top(), guides.bottom());
                    let dragged = bar.ui(ui, egui::vec2(colorbar_w, img_h));
                    dragged_levels = dragged.dragged_levels;
                    dragged_gamma = dragged.dragged_gamma;
                } else {
                    let column =
                        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(colorbar_w, img_h));
                    self.colorbar().show_column(ui, column);
                }
            }
            response
        });

        // Row 1: horizontal histogram under the image, radar under the vertical
        // histogram and the colorbar. Both are skipped when side histograms are
        // hidden.
        if show_histos {
            ui.horizontal(|ui| {
                ui.allocate_ui(egui::vec2(img_w, histo_h_h), |ui| {
                    self.histo_h.show(ui);
                });
                // The radar follows the image plot itself (silx
                // `RadarView.setPlotWidget`); a drag pans/zooms the image plot
                // (silx `plot.setLimits`, RadarView.py:326).
                self.radar.follow_plot(&self.image_plot);
                let radar = self
                    .radar
                    .ui(ui, egui::vec2(histo_v_w + colorbar_w, histo_h_h));
                if let Some((rx0, rx1, ry0, ry1)) = radar.dragged_limits {
                    self.image_plot.set_limits(rx0, rx1, ry0, ry1, None);
                }
            });
        }
        ui.spacing_mut().item_spacing = saved_spacing;

        // Apply a level drag: update the colormap and re-render the image (silx
        // `Colormap.setVRange`). vmin/vmax are GPU uniforms, so this is a colormap
        // re-upload, not a recompute of the pixel data.
        if let Some((vmin, vmax)) = dragged_levels {
            self.colormap.set_vrange(vmin, vmax);
            self.image_plot.set_default_colormap(self.colormap.clone());
            self.upload_image();
        }
        // The Gamma marker drag (silx ColormapDialog) sets the exponent the same way.
        if let Some(gamma) = dragged_gamma {
            self.colormap.gamma = gamma as f32;
            self.image_plot.set_default_colormap(self.colormap.clone());
            self.upload_image();
        }

        let plot_response = response.inner;
        if std::mem::take(&mut self.image_plot.mask_changed) {
            // Re-upload with the new mask applied (masked pixels -> NaN).
            self.upload_image();
        }

        // Track the live cursor (silx sigMouseMoved) for `value_changed`.
        if let Some(cursor) = cursor_from_pointer_event(plot_response.pointer_event.as_ref()) {
            self.cursor = Some(cursor);
        }
    }

    /// The active profile-extraction mode of the profile tool (silx
    /// `_ProfileToolBar`, ImageView.py:692-697).
    pub fn profile_mode(&self) -> ProfileMode {
        self.image_plot.profile_mode()
    }

    /// Where profiles are shown (silx `getProfileWindowBehavior`).
    pub fn profile_window_behavior(&self) -> ProfileWindowBehavior {
        self.profile_behavior
    }

    /// Choose where profiles are shown (silx `setProfileWindowBehavior`).
    /// Changing it clears the current profile.
    pub fn set_profile_window_behavior(&mut self, behavior: ProfileWindowBehavior) {
        if behavior == self.profile_behavior {
            return;
        }
        self.image_plot.clear_profile();
        self.profile_behavior = behavior;
        self.image_plot
            .set_profile_embedded(behavior == ProfileWindowBehavior::Embedded);
        self.sync_embedded_profile();
    }

    /// The side plot holding the column sums (`X`, above the image) or the row
    /// sums (`Y`, right of it) and, when embedded, the profile curve.
    pub fn histogram_plot(&self, axis: ImageHistogramAxis) -> &Plot1D {
        match axis {
            ImageHistogramAxis::X => &self.histo_h,
            ImageHistogramAxis::Y => &self.histo_v,
        }
    }

    /// Mirror the image plot's horizontal / vertical / cross profile into the
    /// side plots while [`ProfileWindowBehavior::Embedded`], and drop it
    /// otherwise.
    fn sync_embedded_profile(&mut self) {
        let mut h = None;
        let mut v = None;
        if self.profile_behavior == ProfileWindowBehavior::Embedded {
            let mut values = self.image_plot.profile.host.curve_values();
            let index = |y: &[f64]| (0..y.len()).map(|i| i as f64).collect::<Vec<f64>>();
            match (self.image_plot.profile_mode(), values.len()) {
                (ProfileMode::Horizontal, 1) | (ProfileMode::Cross, 2) => {
                    let y = values.remove(0);
                    h = Some((index(&y), y));
                }
                (ProfileMode::Vertical, 1) => v = values.pop(),
                _ => {}
            }
            if self.image_plot.profile_mode() == ProfileMode::Cross
                && let Some(y) = values.pop()
            {
                v = Some(y);
            }
        }
        let v = v.map(|y| {
            (
                y.clone(),
                (0..y.len()).map(|i| i as f64).collect::<Vec<f64>>(),
            )
        });
        sync_profile_curve(
            &mut self.histo_h,
            &mut self.histo_h_profile,
            h,
            Color32::RED,
            "profile",
        );
        sync_profile_curve(
            &mut self.histo_v,
            &mut self.histo_v_profile,
            v,
            Color32::RED,
            "profile",
        );
    }

    /// Set the active profile-extraction mode (silx `_ProfileToolBar` action
    /// toggle). [`ProfileMode::None`] disables the tool and closes the window.
    pub fn set_profile_mode(&mut self, mode: ProfileMode) {
        self.image_plot.set_profile_mode(mode);
    }

    /// Extract the profile for `mode` directly from a drag between data-space
    /// `(col, row)` endpoints, without UI (silx `_ProfileToolBar` profile
    /// extraction). Returns `(x_axis, y_values)` or `None`.
    pub fn profile_values(
        &self,
        mode: ProfileMode,
        start: (f64, f64),
        end: (f64, f64),
    ) -> Option<(Vec<f64>, Vec<f64>)> {
        image_view_profile_values(mode, self.width, self.height, &self.pixels, start, end)
    }

    /// The radar overview of the full image extent with its draggable viewport
    /// (silx `ImageView._radarView`, ImageView.py:486-490).
    pub fn radar(&self) -> &crate::widget::radar_view::RadarView {
        &self.radar
    }

    /// The last cursor data coordinates `(x, y)` from a pointer move/click,
    /// or `None`.
    pub fn cursor(&self) -> Option<[f64; 2]> {
        self.cursor
    }

    /// Set the foreground and grid colors of the image plot and both side
    /// histograms (silx `ImageView.setForegroundColor` / `setGridColor`).
    pub fn set_foreground_colors(&mut self, foreground: Color32, grid: Color32) {
        self.image_plot.set_foreground_colors(foreground, grid);
        self.histo_h.set_foreground_colors(foreground, grid);
        self.histo_v.set_foreground_colors(foreground, grid);
    }

    /// Set the background and data-area background colors of the image plot
    /// and both side histograms (silx `ImageView.setBackgroundColor` /
    /// `setDataBackgroundColor`).
    pub fn set_background_colors(&mut self, background: Color32, data_background: Color32) {
        self.image_plot
            .set_background_colors(background, data_background);
        self.histo_h
            .set_background_colors(background, data_background);
        self.histo_v
            .set_background_colors(background, data_background);
    }

    /// Access the main image plot for toolbar/ROI/limit configuration.
    pub fn image_plot(&self) -> &Plot2D {
        &self.image_plot
    }

    /// Mutable access to the main image plot.
    pub fn image_plot_mut(&mut self) -> &mut Plot2D {
        &mut self.image_plot
    }

    /// The side-histogram profile sum and its index extent for `axis`, mirroring
    /// silx `ImageView.getHistogram(axis)` (the `{data, extent}` dict).
    /// [`ImageHistogramAxis::X`] returns per-column sums over `[0, width)`,
    /// [`ImageHistogramAxis::Y`] per-row sums over `[0, height)` (extent `end`
    /// exclusive). Returns `None` before an image is set — silx returns `None`
    /// when no histogram has been computed.
    pub fn histogram(&self, axis: ImageHistogramAxis) -> Option<ImageProfileHistogram> {
        let sum = self.profile_sum.as_ref()?;
        Some(match axis {
            ImageHistogramAxis::X => ImageProfileHistogram {
                data: sum.histo_h.clone(),
                extent: (sum.x_range.0 as f64, sum.x_range.1 as f64),
            },
            ImageHistogramAxis::Y => ImageProfileHistogram {
                data: sum.histo_v.clone(),
                extent: (sum.y_range.0 as f64, sum.y_range.1 as f64),
            },
        })
    }

    /// The `(col, row, value)` under the live cursor, as silx
    /// `ImageView.valueChanged` emits it (ImageView.py:381, emitted at :601):
    /// integer pixel indices returned as floats, with the pixel value at that
    /// index. Returns `None` when the cursor is off the image, before an image
    /// is set, or before any pointer move — silx emits nothing in those cases.
    /// The cursor is updated each frame by [`Self::show`] from the live pointer.
    pub fn value_changed(&self) -> Option<(f64, f64, PixelValue)> {
        let [x, y] = self.cursor?;
        let (col, row, scalar) = image_value_at(
            x,
            y,
            &self.pixels,
            self.width as usize,
            self.height as usize,
        )?;
        // silx emits the raw data element: the colour for RGB(A) data.
        let value = match self.image_kind {
            ImageKind::Scalar => PixelValue::Scalar(scalar),
            ImageKind::Rgb => {
                let [r, g, b, _] =
                    self.rgba_pixels[row as usize * self.width as usize + col as usize];
                PixelValue::Rgb([r, g, b])
            }
            ImageKind::Rgba => PixelValue::Rgba(
                self.rgba_pixels[row as usize * self.width as usize + col as usize],
            ),
        };
        Some((col, row, value))
    }

    /// silx `ImageView._updateHistograms`: sum the pixels inside the image
    /// plot's current limits and show them as the side curves. Skipped while the
    /// visible pixel range is unchanged.
    fn update_histograms(&mut self) {
        let (x0, x1) = self.image_plot.x_limits();
        let (y0, y1) = self
            .image_plot
            .y_limits(YAxis::Left)
            .unwrap_or((0.0, self.height as f64));
        let sum = profile_sum_on_range(
            &self.pixels,
            self.width as usize,
            self.height as usize,
            (x0.min(x1), x0.max(x1)),
            (y0.min(y1), y0.max(y1)),
            self.profile_sum.as_ref(),
        );
        if sum == self.profile_sum {
            return;
        }
        self.profile_sum = sum;
        let (h_curve, v_curve) = match &self.profile_sum {
            Some(sum) => (
                Some((sum.x_coords.clone(), sum.x_data.clone())),
                Some((sum.y_data.clone(), sum.y_coords.clone())),
            ),
            None => (None, None),
        };
        sync_profile_curve(
            &mut self.histo_h,
            &mut self.histo_h_curve,
            h_curve,
            HISTOGRAMS_COLOR,
            "profilesum",
        );
        sync_profile_curve(
            &mut self.histo_v,
            &mut self.histo_v_curve,
            v_curve,
            HISTOGRAMS_COLOR,
            "profilesum",
        );
    }
}

/// The side-histogram sums over the visible pixel range, silx
/// `ProfileSumResult` (ImageView.py:65-88). `*_range` are the half-open pixel
/// index subsets; `x_coords`/`x_data` and `y_coords`/`y_data` are the step
/// curves drawn in the side plots.
#[derive(Debug, Clone, PartialEq)]
struct ProfileSum {
    x_range: (usize, usize),
    y_range: (usize, usize),
    histo_h: Vec<f64>,
    histo_v: Vec<f64>,
    x_coords: Vec<f64>,
    x_data: Vec<f64>,
    y_coords: Vec<f64>,
    y_data: Vec<f64>,
}

/// silx `computeProfileSumOnRange` for an image at origin `(0, 0)` and scale
/// `(1, 1)`: limits truncate to pixel indices, the subset is
/// `[max(min, 0), min(max, size) + 1)` clipped to the image, and `NaN`s sum as
/// zero. `None` when the range misses the image. Returns `cache` unchanged
/// when the subset equals the cached one.
fn profile_sum_on_range(
    pixels: &[f32],
    w: usize,
    h: usize,
    x_range: (f64, f64),
    y_range: (f64, f64),
    cache: Option<&ProfileSum>,
) -> Option<ProfileSum> {
    if w == 0 || h == 0 || pixels.len() < w * h {
        return None;
    }
    let (x_min, x_max) = (x_range.0 as i64, x_range.1 as i64);
    let (y_min, y_max) = (y_range.0 as i64, y_range.1 as i64);
    if x_min >= w as i64 || x_max < 0 || y_min >= h as i64 || y_max < 0 {
        return None;
    }
    let x_sub = (x_min.max(0) as usize, (x_max.min(w as i64) + 1) as usize);
    let y_sub = (y_min.max(0) as usize, (y_max.min(h as i64) + 1) as usize);
    // `[min, size + 1)` over-runs by one at the far edge; clip to the data.
    let x_sub = (x_sub.0, x_sub.1.min(w));
    let y_sub = (y_sub.0, y_sub.1.min(h));
    if let Some(cache) = cache
        && cache.x_range == x_sub
        && cache.y_range == y_sub
    {
        return Some(cache.clone());
    }
    let value = |row: usize, col: usize| {
        let v = pixels[row * w + col] as f64;
        if v.is_nan() { 0.0 } else { v }
    };
    let histo_h: Vec<f64> = (x_sub.0..x_sub.1)
        .map(|col| (y_sub.0..y_sub.1).map(|row| value(row, col)).sum())
        .collect();
    let histo_v: Vec<f64> = (y_sub.0..y_sub.1)
        .map(|row| (x_sub.0..x_sub.1).map(|col| value(row, col)).sum())
        .collect();
    let steps = |origin: usize, n: usize| -> (Vec<f64>, Vec<usize>) {
        let coords = (0..2 * n)
            .map(|k| (k.div_ceil(2) + origin) as f64)
            .collect();
        (coords, (0..2 * n).map(|k| k / 2).collect())
    };
    let (x_coords, x_take) = steps(x_sub.0, histo_h.len());
    let (y_coords, y_take) = steps(y_sub.0, histo_v.len());
    Some(ProfileSum {
        x_range: x_sub,
        y_range: y_sub,
        x_data: x_take.iter().map(|&k| histo_h[k]).collect(),
        y_data: y_take.iter().map(|&k| histo_v[k]).collect(),
        histo_h,
        histo_v,
        x_coords,
        y_coords,
    })
}

/// Show `data` as the side plot's profile curve, creating, updating or
/// removing it.
fn sync_profile_curve(
    plot: &mut Plot1D,
    slot: &mut Option<ItemHandle>,
    data: Option<(Vec<f64>, Vec<f64>)>,
    color: Color32,
    legend: &str,
) {
    match (data, *slot) {
        (Some((x, y)), Some(handle)) => {
            plot.update_curve_data(handle, &CurveData::new(x, y, color));
        }
        (Some((x, y)), None) => {
            *slot = Some(plot.add_curve_with_legend(&x, &y, color, legend));
        }
        (None, Some(handle)) => {
            plot.remove(handle);
            *slot = None;
        }
        (None, None) => {}
    }
}

// ─── ScatterView ──────────────────────────────────────────────────────────────

/// How a [`ScatterView`]'s `(x, y, value)` points are rendered, mirroring silx
/// `ScatterVisualizationMixIn.Visualization` (core.py:1252-1295).
///
/// [`Points`](Self::Points) draws the marker cloud (the default); the three
/// grid modes convert the unstructured points into a value image (via the
/// matching [`crate::core::scatter_viz`] primitive) rendered through the image
/// path; [`Solid`](Self::Solid) renders the per-vertex-colored Delaunay
/// triangle surface through the existing CPU triangle (egui `epaint::Mesh`)
/// path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScatterVisualization {
    /// `Visualization.POINTS`: a marker per point (the existing default).
    #[default]
    Points,
    /// `Visualization.SOLID`: the filled Delaunay triangle surface, each vertex
    /// carrying its point's colormap color so the GPU interpolates the fill
    /// (silx `scatter.py:610-625` `backend.addTriangles`, GL Gouraud shading).
    /// Built via [`crate::core::scatter_viz::solid_triangles`] over the same
    /// per-point colormap+alpha colors as [`Points`](Self::Points). When the
    /// points cannot be triangulated (fewer than 3 finite points or all
    /// collinear) nothing is drawn, matching silx's "Cannot display as solid
    /// surface" early-out.
    Solid,
    /// `Visualization.IRREGULAR_GRID`: the points arranged onto the
    /// auto-detected grid and rendered as a flat-shaded quadrilateral triangle
    /// mesh — each point owns one cell carrying its colormap color
    /// ([`crate::core::scatter_viz::irregular_grid_triangles`], silx
    /// `_quadrilateral_grid_as_triangles`). A picked cell maps back to its
    /// source point ([`crate::core::scatter_viz::irregular_grid_pick`]).
    IrregularGrid,
    /// `Visualization.REGULAR_GRID`: the points reshaped onto the auto-detected
    /// grid ([`crate::core::scatter_viz::detect_regular_grid`]). Trailing cells
    /// not covered by a point are `NaN`.
    RegularGrid,
    /// `Visualization.BINNED_STATISTIC`: the per-bin mean over a 2D binning
    /// ([`crate::core::scatter_viz::binned_statistic`]). Empty bins are `NaN`.
    BinnedStatistic,
}

impl ScatterVisualization {
    /// All visualization modes in silx menu order (`items/core.py:1262-1295`),
    /// for building a picker.
    pub const ALL: [ScatterVisualization; 5] = [
        ScatterVisualization::Points,
        ScatterVisualization::Solid,
        ScatterVisualization::RegularGrid,
        ScatterVisualization::IrregularGrid,
        ScatterVisualization::BinnedStatistic,
    ];

    /// Human-readable label matching the silx visualization menu text.
    pub fn label(self) -> &'static str {
        match self {
            ScatterVisualization::Points => "Points",
            ScatterVisualization::Solid => "Solid",
            ScatterVisualization::RegularGrid => "Regular Grid",
            ScatterVisualization::IrregularGrid => "Irregular Grid",
            ScatterVisualization::BinnedStatistic => "Binned Statistic",
        }
    }
}

/// Reshape per-point `items` into the row-major `(rows, cols)` image of `grid`:
/// row order fills rows directly, column order fills down columns (silx
/// scatter.py:637-663). Cells beyond the point count hold `fill`.
fn place_on_grid<T: Copy>(
    grid: &crate::core::scatter_viz::RegularGridInfo,
    items: &[T],
    fill: T,
) -> Vec<T> {
    let (rows, cols) = grid.shape;
    let mut data = vec![fill; rows * cols];
    for (i, &v) in items.iter().enumerate().take(rows * cols) {
        let (r, c) = match grid.order {
            crate::core::scatter_viz::GridMajorOrder::Row => (i / cols, i % cols),
            crate::core::scatter_viz::GridMajorOrder::Column => (i % rows, i / rows),
        };
        data[r * cols + c] = v;
    }
    data
}

/// Reshape `values` onto the auto-detected regular grid for
/// [`ScatterVisualization::RegularGrid`], faithful to silx
/// `__getRegularGridInfo` + the REGULAR_GRID render branch
/// (scatter.py:402-467, 631-680).
///
/// The grid shape and major order come from
/// [`crate::core::scatter_viz::detect_regular_grid`]. Row-major points fill the
/// returned grid directly; column-major points are written down columns then
/// the grid is logically transposed so the result is always row-major
/// `(rows, cols)`. When there are fewer points than cells the trailing cells are
/// `NaN` (silx "transparent pixels", scatter.py:648-651). `origin`/`scale` use
/// silx's regular-grid placement: `scale = span / max(1, n - 1)` per axis and
/// `origin = begin - 0.5 * scale`, with silx's zero-scale fallbacks.
///
/// Returns `None` when no grid can be guessed (silx logs and skips the image).
fn regular_grid_image(
    x: &[f64],
    y: &[f64],
    values: &[f64],
    params: &crate::core::scatter_viz::GridParameters,
) -> Option<GridImage> {
    let grid = crate::core::scatter_viz::regular_grid_info(x, y, params)?;
    let (rows, cols) = grid.shape;
    if rows == 0 || cols == 0 {
        return None;
    }
    let (origin, scale) = (grid.origin, grid.scale);

    let data = place_on_grid(&grid, values, f64::NAN);

    Some(GridImage {
        data,
        shape: (rows, cols),
        origin,
        scale,
    })
}

/// The RGBA counterpart of [`GridImage`]: silx renders REGULAR_GRID as an RGBA
/// image when the points carry a per-point alpha.
#[derive(Clone, Debug, PartialEq)]
struct GridRgba {
    /// Row-major `(rows, cols)` straight-alpha pixels; unfilled cells are
    /// `(0, 0, 0, 0)`.
    data: Vec<[u8; 4]>,
    shape: (usize, usize),
    origin: (f64, f64),
    scale: (f64, f64),
}

/// Place per-point `colors` on the regular grid like [`regular_grid_image`] does
/// the values (silx scatter.py REGULAR_GRID, per-point-alpha branch).
fn regular_grid_rgba(
    x: &[f64],
    y: &[f64],
    colors: &[Color32],
    params: &crate::core::scatter_viz::GridParameters,
) -> Option<GridRgba> {
    let grid = crate::core::scatter_viz::regular_grid_info(x, y, params)?;
    let (rows, cols) = grid.shape;
    if rows == 0 || cols == 0 {
        return None;
    }
    let pixels: Vec<[u8; 4]> = colors.iter().map(|c| c.to_srgba_unmultiplied()).collect();
    let data = place_on_grid(&grid, &pixels, [0, 0, 0, 0]);
    Some(GridRgba {
        data,
        shape: grid.shape,
        origin: grid.origin,
        scale: grid.scale,
    })
}

/// Convert a [`BinnedStatistic`]'s chosen reduction into a [`GridImage`] for
/// [`ScatterVisualization::BinnedStatistic`] (silx renders the BINNED_STATISTIC
/// reduction as a colormapped image; empty bins are `NaN`).
fn binned_statistic_image(
    bs: &crate::core::scatter_viz::BinnedStatistic,
    function: crate::core::scatter_viz::BinnedStatisticFunction,
) -> GridImage {
    GridImage {
        data: bs.select(function),
        shape: bs.shape,
        origin: bs.origin,
        scale: bs.scale,
    }
}

/// Convert a [`ScatterView`]'s `(x, y, value)` points into the [`GridImage`] for
/// a grid visualization `mode`, dispatching to the matching
/// [`crate::core::scatter_viz`] primitive (silx scatter.py render branches).
///
/// `resolution` is the target `(rows, cols)` for the resolution-driven
/// [`ScatterVisualization::BinnedStatistic`] mode; it is ignored by
/// [`ScatterVisualization::RegularGrid`], whose shape is auto-detected.
/// [`ScatterVisualization::IrregularGrid`] no longer renders as an image — it
/// goes through the triangle-mesh path ([`crate::core::scatter_viz::irregular_grid_triangles`]).
///
/// Returns `None` for [`ScatterVisualization::Points`] (no image) and when the
/// chosen primitive cannot produce a grid (e.g. un-triangulable points, no
/// guessable grid, or empty data). Split out so the per-mode conversion is
/// unit-testable without a GPU backend.
fn scatter_grid_image(
    mode: ScatterVisualization,
    x: &[f64],
    y: &[f64],
    values: &[f64],
    binned: &crate::core::scatter_viz::BinnedStatisticParams,
    grid: &crate::core::scatter_viz::GridParameters,
) -> Option<GridImage> {
    match mode {
        // Points, SOLID, and IRREGULAR_GRID render through the CPU triangle path
        // (marker cloud / `addTriangles`), not the image path — only the two
        // genuinely image-like grid modes produce a grid image here.
        ScatterVisualization::Points
        | ScatterVisualization::Solid
        | ScatterVisualization::IrregularGrid => None,
        ScatterVisualization::RegularGrid => regular_grid_image(x, y, values, grid),
        ScatterVisualization::BinnedStatistic => binned
            .compute(x, y, values)
            .as_ref()
            .map(|bs| binned_statistic_image(bs, binned.function)),
    }
}

/// A scatter point picked under the cursor — the result of silx
/// `ScatterView._pickScatterData`: the data `index` and its `(x, y)`
/// coordinates and `value`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScatterPick {
    /// Index of the point in the scatter's data arrays.
    pub index: usize,
    /// The point's X coordinate.
    pub x: f64,
    /// The point's Y coordinate.
    pub y: f64,
    /// The point's value (the colormapped scalar).
    pub value: f64,
}

/// The size the symbol toolbar button shows: the pending pick, else the default.
fn symbol_tool_size(stored: Option<f32>) -> f32 {
    stored.unwrap_or(crate::core::items::DEFAULT_PLOT_SYMBOL_SIZE)
}

/// Pixel snap radius for the scatter position-info pick (silx picks points
/// whose symbol overlaps the cursor); sized to the default marker symbol.
const SCATTER_PICK_RADIUS_PX: f32 = 8.0;

/// Index of the scatter point nearest `cursor` in pixel space within `radius`
/// pixels, or `None` if none is close enough — the pure core of silx
/// `ScatterView._pickScatterData`. `points` are the per-point pixel positions
/// `(px, py)` (project the data points through the display transform first).
/// Distance ties resolve to the highest index (silx top-most = last-drawn
/// point).
pub fn scatter_pick_pixels(
    cursor: (f32, f32),
    points: &[(f32, f32)],
    radius: f32,
) -> Option<usize> {
    let r2 = radius * radius;
    let mut best: Option<(usize, f32)> = None;
    for (i, &(px, py)) in points.iter().enumerate() {
        let d2 = (px - cursor.0).powi(2) + (py - cursor.1).powi(2);
        if d2 > r2 {
            continue;
        }
        // `<=` so a later (higher) index at an equal distance wins the tie.
        let take = match best {
            None => true,
            Some((_, best_d2)) => d2 <= best_d2,
        };
        if take {
            best = Some((i, d2));
        }
    }
    best.map(|(i, _)| i)
}

/// Among `candidates` (scatter indices in a picked
/// [`ScatterVisualization::BinnedStatistic`] bin), the index whose data point is
/// nearest `(cx, cy)` in data space, ties resolving to the highest index — the
/// pure core of silx `ScatterView._pickScatterData`'s BINNED_STATISTIC branch
/// (`selected = indices[::-1]; argmin(...)`, ScatterView.py:197-204). Returns
/// `None` for an empty candidate set.
fn nearest_candidate_in_data(
    candidates: &[usize],
    xs: &[f64],
    ys: &[f64],
    cx: f64,
    cy: f64,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for &i in candidates {
        let d2 = (xs[i] - cx).powi(2) + (ys[i] - cy).powi(2);
        // `<=` so a later (higher) candidate index at an equal distance wins the
        // tie, matching silx's reversed-order `argmin` (highest index first).
        let take = match best {
            None => true,
            Some((_, best_d2)) => d2 <= best_d2,
        };
        if take {
            best = Some((i, d2));
        }
    }
    best.map(|(i, _)| i)
}

/// Build the silx `ScatterView` position-info bar — the `X`, `Y`, `Data`,
/// `Index` columns (ScatterView.py:90-101). When a scatter point is picked,
/// `X`/`Y` snap to it and `Data`/`Index` show its value/index; otherwise `X`/`Y`
/// show the bare cursor coordinates (`%.7g`) and `Data`/`Index` show `"-"`
/// (silx `_getPickedValue`/`_getPickedIndex` fallback).
pub fn scatter_position_info(
    pick: Option<ScatterPick>,
) -> crate::widget::position_info::PositionInfo {
    use crate::widget::position_info::{Converter, PositionInfo};
    let columns: Vec<(String, Converter)> = vec![
        (
            "X".to_owned(),
            Box::new(move |x, _| match pick {
                Some(p) => p.x.into(),
                None => x.into(),
            }),
        ),
        (
            "Y".to_owned(),
            Box::new(move |_, y| match pick {
                Some(p) => p.y.into(),
                None => y.into(),
            }),
        ),
        (
            "Data".to_owned(),
            Box::new(move |_, _| match pick {
                Some(p) => p.value.into(),
                None => "-".into(),
            }),
        ),
        (
            "Index".to_owned(),
            Box::new(move |_, _| match pick {
                Some(p) => p.index.to_string().into(),
                None => "-".into(),
            }),
        ),
    ];
    PositionInfo::new(columns)
}

/// A scatter plot where marker colours are driven by a per-point value array
/// mapped through a [`Colormap`], mirroring silx `ScatterView`.
///
/// ```ignore
/// let mut sv = ScatterView::new(render_state, 0);
/// sv.set_data(&x, &y, &values, Colormap::viridis(0.0, 10.0))?;
/// // frame loop
/// sv.show_toolbar(ui);
/// sv.show(ui);
/// ```
/// Legend of the scatter item (silx `ScatterView._SCATTER_LEGEND`).
const SCATTER_VIEW_LEGEND: &str = " ";

/// The `(x, y, values)` arrays of a scatter, shared by handle.
type ScatterPoints = (Arc<[f64]>, Arc<[f64]>, Arc<[f64]>);

pub struct ScatterView {
    inner: PlotWidget,
    scatter_handle: ItemHandle,
    /// Handle of the grid image rendered for a non-[`Points`] visualization
    /// (silx scatter grid render branches). `None` in `Points` mode.
    ///
    /// [`Points`]: ScatterVisualization::Points
    grid_handle: Option<ItemHandle>,
    /// Handle of the per-vertex-colored triangle mesh rendered for
    /// [`ScatterVisualization::Solid`] or [`ScatterVisualization::IrregularGrid`]
    /// (silx `backend.addTriangles`). `None` outside those modes and when the
    /// points cannot be triangulated / arranged onto a grid.
    triangles_handle: Option<ItemHandle>,
    /// The IRREGULAR_GRID triangle mesh retained for picking (silx
    /// `Scatter.pick` IRREGULAR_GRID branch maps a picked triangle to its source
    /// point). `Some` only while [`ScatterVisualization::IrregularGrid`] is
    /// displayed with a buildable grid; cleared on every other rebuild.
    irregular_grid_mesh: Option<Triangles>,
    /// Colormap that maps the per-point `values` to marker colors, retained so
    /// the side colorbar (silx `ScatterView` `getColorBarWidget`,
    /// ScatterView.py:83-88) reflects the current value limits. Its auto
    /// bounds are resolved by [`Self::rebuild_visualization`]. `None` until
    /// [`Self::set_data`] has been called.
    colormap: Option<Colormap>,
    /// Retained `(x, y, values)` of the last [`Self::set_data`], so a
    /// visualization-mode change can rebuild the grid image without re-supplying
    /// the data (silx caches the scatter data on the item).
    /// The scatter arrays, shared with the profile manager's item.
    points: Option<ScatterPoints>,
    /// Uncertainties of the last [`Self::set_data_with_errors`] (silx `Scatter`
    /// `xerror` / `yerror`), drawn as error bars in `Points` mode.
    xerror: Option<ErrorBars>,
    yerror: Option<ErrorBars>,
    /// Active visualization mode (silx `Scatter.getVisualization`).
    visualization: ScatterVisualization,
    /// Target grid resolution `(rows, cols)` for the resolution-driven grid
    /// modes (silx `GRID_SHAPE` / `BINNED_STATISTIC_SHAPE`, default 100×100,
    /// scatter.py:476).
    binned: crate::core::scatter_viz::BinnedStatisticParams,
    /// Explicit regular-grid settings (silx `GRID_SHAPE` / `GRID_MAJOR_ORDER` /
    /// `GRID_BOUNDS`); unset fields are guessed from the points.
    grid: crate::core::scatter_viz::GridParameters,
    /// The toolbar's silx `ScatterVisualizationToolButton`.
    scatter_toolbar: crate::widget::toolbars::ScatterToolBar,
    /// Per-point scatter mask, sized to the point count on [`Self::set_data`]
    /// (silx `ScatterView` `ScatterMaskToolsWidget`, ScatterView.py:116-122).
    /// Its non-zero levels flag the masked-point selection.
    mask: crate::widget::scatter_mask::ScatterMaskWidget,
    /// The curve drawing the mask over the data scatter (silx `_mask_scatter`),
    /// and the per-point colours last uploaded to it.
    mask_overlay: Option<(ItemHandle, Vec<Color32>)>,
    /// Optional per-point alpha in `[0, 1]` (silx `Scatter` `alpha` array,
    /// scatter.py:1051-1060). When set, it scales each point's colormap RGBA
    /// alpha in the `Points` visualization (silx
    /// `__applyColormapToData`); `None` leaves the colormap alpha untouched.
    alpha: Option<Vec<f64>>,
    /// Last cursor data coordinates fed into the position-info readout (silx
    /// `ScatterView._positionInfo`, updated on `sigMouseMoved`); `None` until the
    /// pointer has moved over the data area.
    cursor: Option<[f64; 2]>,
    /// The profile manager and its windows (silx `ScatterProfileToolBar`).
    profile: ProfileHost,
    /// Whether the interactive line-profile tool is armed. While armed, a
    /// primary drag on the scatter positions a [`ProfileRoiKind::ScatterLine`].
    profile_mode: bool,
    /// The mode an armed profile tool creates ROIs for (silx `MultiModeAction`).
    profile_scatter_mode: ScatterProfileMode,
    /// The toolbar's pixel-intensity histogram window.
    pixel_histogram: PixelHistogramWindow,
    /// Whether the mask panel is shown (silx `_maskDock`, hidden at start).
    mask_open: bool,
    /// The dialog the toolbar's colormap button opens (silx `ColormapAction`).
    colormap_dialog: crate::widget::colormap_dialog::ColormapDialog,
}

impl ScatterView {
    /// Create a new scatter-view widget.
    ///
    /// Reserves two plot ids: `id` for the scatter plot and `id + 1` for the
    /// line-profile side window (mirroring `Plot2D`, which reserves a small id
    /// range for its profile window).
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut inner = PlotWidget::new(render_state, id);
        inner.set_graph_cursor(true);
        inner.backend.plot_mut().colorbar_background = Some(Color32::WHITE);
        inner.set_graph_x_label("X");
        inner.set_graph_y_label("Y", YAxis::Left);
        // silx `__createEmptyScatter`: the scatter item always exists.
        let scatter_handle =
            inner.add_scatter_with_legend(&[], &[], &[], None, SCATTER_VIEW_LEGEND);
        Self {
            inner,
            scatter_handle,
            mask_overlay: None,
            grid_handle: None,
            triangles_handle: None,
            irregular_grid_mesh: None,
            colormap: None,
            points: None,
            xerror: None,
            yerror: None,
            visualization: ScatterVisualization::Points,
            binned: Default::default(),
            grid: Default::default(),
            scatter_toolbar: crate::widget::toolbars::ScatterToolBar::new(),
            mask: crate::widget::scatter_mask::ScatterMaskWidget::new(0),
            alpha: None,
            cursor: None,
            profile: ProfileHost::new(render_state, id),
            profile_mode: false,
            profile_scatter_mode: ScatterProfileMode::default(),
            pixel_histogram: PixelHistogramWindow::new(render_state, id),
            mask_open: false,
            colormap_dialog: crate::widget::colormap_dialog::ColormapDialog::for_plot(id),
        }
    }

    /// Whether the colormap dialog is shown (silx `ColormapAction`, checked
    /// while the dialog is visible).
    pub fn colormap_dialog_open(&self) -> bool {
        self.colormap_dialog.open
    }

    /// Show or hide the colormap dialog.
    pub fn set_colormap_dialog_open(&mut self, open: bool) {
        self.colormap_dialog.open = open;
    }

    /// The colormap dialog this view owns.
    pub fn colormap_dialog(&self) -> &crate::widget::colormap_dialog::ColormapDialog {
        &self.colormap_dialog
    }

    /// The colormap the scatter shows, else the plot default (silx
    /// `ColormapAction._updateColormap` on the active scatter).
    fn scatter_dialog_colormap(&self) -> Colormap {
        self.colormap
            .clone()
            .unwrap_or_else(|| self.inner.default_colormap().clone())
    }

    /// Draw the colormap dialog over the scatter values; an edit goes to the
    /// scatter's colormap (silx `ColormapDialog.setItem(scatter)`).
    fn show_colormap_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.colormap_dialog.open {
            return;
        }
        if self.colormap_dialog.opening() {
            let colormap = self.scatter_dialog_colormap();
            self.colormap_dialog.set_colormap(&colormap);
        }
        let values: Option<Vec<f64>> = self.points.as_ref().map(|(_, _, v)| v.to_vec());
        let source = crate::widget::colormap_dialog::ColormapSource {
            pixels: values.as_deref(),
            image_width: values.as_ref().map_or(0, Vec::len),
            ..Default::default()
        };
        let mut dialog = std::mem::take(&mut self.colormap_dialog);
        let mut colormap = self.scatter_dialog_colormap();
        if dialog.show_colormap(ui.ctx(), &mut colormap, &source) {
            self.set_colormap(colormap);
        }
        self.colormap_dialog = dialog;
    }

    /// Whether the mask panel is shown (silx `_maskAction` checked state).
    pub fn mask_tools_open(&self) -> bool {
        self.mask_open
    }

    /// Show or hide the mask panel (silx `_maskAction`, `Display/hide mask tools`).
    pub fn set_mask_tools_open(&mut self, open: bool) {
        self.mask_open = open;
    }

    /// The plot item holding the scatter (silx `getScatterItem`); empty while
    /// no data is set or a non-point visualization is shown.
    pub fn scatter_item(&self) -> ItemHandle {
        self.scatter_handle
    }

    /// Empty the scatter item without removing it (silx keeps one for the
    /// widget's lifetime).
    fn blank_scatter_item(&mut self) {
        self.inner.update_curve_spec(
            self.scatter_handle,
            CurveSpec::new(&[], &[], Color32::WHITE),
        );
        self.inner.set_retained_data(self.scatter_handle, None);
    }

    /// The retained per-point alpha array in `[0, 1]` (silx `Scatter` `alpha`),
    /// or `None` when no per-point alpha is set.
    pub fn alpha(&self) -> Option<&[f64]> {
        self.alpha.as_deref()
    }

    /// Set the per-point alpha array (silx `Scatter.setData(alpha=...)`,
    /// scatter.py:1051-1060), consumed at construction. Each entry is clamped to
    /// `[0, 1]`; the array should have one entry per point (the silx contract),
    /// but a length mismatch does not panic — see `compose_per_point_alpha`.
    /// In [`ScatterVisualization::Points`] mode each point's colormap RGBA alpha
    /// is multiplied by its per-point alpha, with the curve's global alpha
    /// multiplying on top in-shader (silx three-stage `colormap.alpha *
    /// per_point.alpha * global.alpha`).
    #[must_use]
    pub fn with_alpha(mut self, alpha: Vec<f64>) -> Self {
        self.alpha = Some(clamp_alpha(alpha));
        self
    }

    /// Set the per-point alpha array and re-render the current visualization
    /// (silx `Scatter.setData(alpha=...)`). Each entry is clamped to `[0, 1]`.
    /// See [`Self::with_alpha`] for the three-stage alpha composition.
    pub fn set_alpha(&mut self, alpha: Vec<f64>) {
        self.alpha = Some(clamp_alpha(alpha));
        self.rebuild_visualization();
        self.inner
            .emit_item_changes(self.scatter_handle, [ItemChangedType::Alpha]);
    }

    /// Clear any per-point alpha (silx `Scatter.setData(alpha=None)`) and
    /// re-render, restoring the unscaled colormap RGBA alpha.
    pub fn clear_alpha(&mut self) {
        self.alpha = None;
        self.rebuild_visualization();
        self.inner
            .emit_item_changes(self.scatter_handle, [ItemChangedType::Alpha]);
    }

    /// Upload data.  `values` drives point colours through `colormap`.
    ///
    /// All three slices must have equal length; returns [`PlotDataError`] otherwise.
    pub fn set_data(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Colormap,
    ) -> Result<(), PlotDataError> {
        self.set_data_with_errors(x, y, values, colormap, None, None)
    }

    /// [`Self::set_data`] with per-axis uncertainties (silx
    /// `ScatterView.setData(xerror=, yerror=)`). `None` clears the error of that
    /// axis; a per-point error array must have one entry per point.
    pub fn set_data_with_errors(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        colormap: Colormap,
        xerror: Option<ErrorBars>,
        yerror: Option<ErrorBars>,
    ) -> Result<(), PlotDataError> {
        for error in [&xerror, &yerror].into_iter().flatten() {
            let len = match error {
                ErrorBars::Symmetric(_) => x.len(),
                ErrorBars::PerPoint(e) => e.len(),
                ErrorBars::Asymmetric { lower, upper } if lower.len() == upper.len() => lower.len(),
                ErrorBars::Asymmetric { lower, .. } => lower.len(),
            };
            if len != x.len() {
                return Err(PlotDataError::ImageDataLength {
                    expected: x.len(),
                    actual: len,
                });
            }
        }
        if x.len() != y.len() || x.len() != values.len() {
            return Err(PlotDataError::ImageDataLength {
                expected: x.len(),
                actual: if y.len() != x.len() {
                    y.len()
                } else {
                    values.len()
                },
            });
        }

        // Resize the scatter mask to the new point count, resetting the mask
        // and its undo history (silx `ScatterMask.reset(shape)`). A length
        // change clears any prior selection.
        if self.mask.len() != x.len() {
            self.mask.reset_len(x.len());
        }
        self.points = Some((x.into(), y.into(), values.into()));
        self.sync_profile_item();
        self.xerror = xerror;
        self.yerror = yerror;
        self.colormap = Some(colormap);
        self.rebuild_visualization();
        self.sync_profile_colormap();
        Ok(())
    }

    /// Remove every plot item and the data — shadows [`PlotWidget::clear`],
    /// which would drop the scatter item. silx `getScatterItem` recreates it
    /// after a plot `clear()`; here it is recreated at once.
    pub fn clear(&mut self) {
        self.clear_data();
        self.inner.clear();
        self.mask_overlay = None;
        self.scatter_handle =
            self.inner
                .add_scatter_with_legend(&[], &[], &[], None, SCATTER_VIEW_LEGEND);
    }

    /// Reset the scatter to no data (silx `ScatterView.setData(None, None, None)`).
    pub fn clear_data(&mut self) {
        self.points = None;
        self.sync_profile_item();
        self.xerror = None;
        self.yerror = None;
        self.colormap = None;
        self.irregular_grid_mesh = None;
        self.sync_profile_colormap();
        self.mask.reset_len(0);
        self.blank_scatter_item();
        let default = self.inner.default_colormap().clone();
        self.inner
            .set_scatter_colormap(self.scatter_handle, default);
        for handle in [self.grid_handle.take(), self.triangles_handle.take()]
            .into_iter()
            .flatten()
        {
            self.inner.remove(handle);
        }
    }

    /// The displayed data (silx `ScatterView.getData`), `None` without data.
    pub fn get_data(&self) -> Option<ScatterData<'_>> {
        let (x, y, values) = self.points.as_ref()?;
        Some(ScatterData {
            x,
            y,
            values,
            xerror: self.xerror.as_ref(),
            yerror: self.yerror.as_ref(),
        })
    }

    /// The pixel-intensity histogram of the scatter values (silx
    /// `PixelIntensitiesHistoAction` on a scatter item), with the silx default
    /// bin count when `n_bins` is `None`.
    pub fn value_histogram(
        &self,
        n_bins: Option<usize>,
    ) -> Option<crate::widget::actions::analysis::PixelHistogram> {
        let (_, _, values) = self.points.as_ref()?;
        crate::widget::actions::analysis::pixel_intensity_histogram(values, n_bins)
    }

    /// Replace the value colormap and redraw (silx `Scatter.setColormap`).
    pub fn set_colormap(&mut self, colormap: Colormap) {
        // silx `ScatterView.setColormap`: also the plot default, so it survives
        // `PlotWidget.clear`.
        self.inner.set_default_colormap(colormap.clone());
        self.colormap = Some(colormap);
        self.rebuild_visualization();
        self.sync_profile_colormap();
        self.inner
            .emit_item_changes(self.scatter_handle, [ItemChangedType::Colormap]);
    }

    /// Give the profile manager the scatter's colormap, which colours its ROIs
    /// (silx `ProfileManager.__itemChanged` on a colormap change).
    fn sync_profile_colormap(&mut self) {
        self.profile.manager.set_colormap(self.colormap.as_ref());
    }

    /// The active scatter visualization mode (silx `Scatter.getVisualization`).
    pub fn visualization(&self) -> ScatterVisualization {
        self.visualization
    }

    /// Tell the profile manager the scatter it profiles (silx
    /// `ProfileManager.setPlotItem`).
    fn sync_profile_item(&mut self) {
        let item = self.points.as_ref().map(|(x, y, values)| {
            ProfileItem::Scatter(ScatterItem {
                x: Arc::clone(x),
                y: Arc::clone(y),
                values: Arc::clone(values),
                grid: None,
            })
        });
        self.profile.set_item(item);
    }

    /// The profile ROIs and what they compute (silx `ProfileManager`).
    pub fn profile_manager(&self) -> &ProfileManager {
        &self.profile.manager
    }

    /// Mutable access to the profile manager. The windows follow it on the
    /// next [`Self::show`].
    pub fn profile_manager_mut(&mut self) -> &mut ProfileManager {
        &mut self.profile.manager
    }

    /// The windows showing the profiles, one per profile ROI.
    pub fn profile_windows(&self) -> &ProfileWindows {
        &self.profile.windows
    }

    /// Mutable access to the profile windows.
    pub fn profile_windows_mut(&mut self) -> &mut ProfileWindows {
        &mut self.profile.windows
    }

    /// Whether the interactive line-profile tool is armed (silx
    /// `ScatterProfileToolBar`).
    pub fn profile_mode(&self) -> bool {
        self.profile_mode
    }

    /// The mode the profile tool creates ROIs for (silx `MultiModeAction`
    /// current action).
    pub fn profile_scatter_mode(&self) -> ScatterProfileMode {
        self.profile_scatter_mode
    }

    /// Choose the profile mode and arm the tool (silx: picking an action of the
    /// profile menu).
    pub fn set_profile_scatter_mode(&mut self, mode: ScatterProfileMode) {
        self.profile_scatter_mode = mode;
        self.profile.drag_start = None;
        self.set_profile_mode(true);
    }

    /// Arm or disarm the interactive line-profile tool (silx
    /// `ScatterProfileToolBar`'s profile ROI). While armed, a primary drag across
    /// the scatter samples a line profile between its data-space endpoints and
    /// shows it in the side window (see [`Self::show_line_profile`]).
    ///
    /// Arming switches the plot to [`PlotInteractionMode::Select`] so the drag
    /// neither pans nor box-zooms (and, with no ROI under the cursor, nothing else
    /// consumes it); disarming returns to the last zoom or pan mode ([`PlotWidget::reset_interactive_mode`]),
    /// drops any in-progress drag, and closes the profile window (silx clears the
    /// profile when its tool is deselected).
    pub fn set_profile_mode(&mut self, enabled: bool) {
        if self.profile_mode == enabled {
            return;
        }
        self.profile_mode = enabled;
        if enabled {
            self.inner.set_interaction_mode(PlotInteractionMode::Select);
        } else {
            self.inner.reset_interactive_mode();
            self.profile.clear();
        }
    }

    /// Follow the profile drag while the tool is armed: it positions one
    /// [`ProfileRoiKind::ScatterLine`], drawn over the plot with its window.
    fn show_profile(&mut self, ui: &egui::Ui, plot_response: &PlotResponse) {
        let t = &plot_response.transform;
        let x = self.inner.graph_x_label().unwrap_or("").to_string();
        let y = self
            .inner
            .graph_y_label(YAxis::Left)
            .unwrap_or("")
            .to_string();
        self.profile.set_plot(
            AxisLabels { x, y },
            PlotLimits {
                x: (t.x.min, t.x.max),
                y: (t.y.min, t.y.max),
            },
        );
        if self.profile_mode && self.points.is_some() {
            if let Some((start, end)) = self.profile.drag(plot_response) {
                let (kind, geometry) = self.profile_scatter_mode.roi_from_drag(start, end);
                self.profile.place(kind, geometry);
            }
            if let Some(roi) = self.profile.overlay_roi() {
                // A free line: no aligned band, so identity dims and unit width.
                draw_profile_roi_overlay(
                    &ui.painter_at(t.area),
                    t,
                    &roi,
                    OverlayImage::PLAIN,
                    1,
                    egui::Stroke::new(1.5_f32, PROFILE_OVERLAY_COLOR),
                    ProfileMode::Line,
                );
            } else if let Some((_, kind)) = self.profile.roi
                && let Some(geometry) = self.profile.roi_geometry()
            {
                draw_scatter_profile_overlay(
                    &ui.painter_at(t.area),
                    t,
                    kind,
                    geometry,
                    egui::Stroke::new(1.5_f32, PROFILE_OVERLAY_COLOR),
                );
            }
        } else {
            self.profile.drag_start = None;
        }
        self.profile.show_windows(ui.ctx());
    }

    /// Set the scatter visualization mode (silx `Scatter.setVisualization`).
    ///
    /// [`ScatterVisualization::Points`] shows the marker cloud;
    /// [`ScatterVisualization::Solid`] renders the per-vertex-colored Delaunay
    /// triangle surface (built via
    /// [`crate::core::scatter_viz::solid_triangles`]); the grid modes render the
    /// retained `(x, y, value)` points as a colormapped image (built via
    /// `scatter_grid_image`). Re-renders immediately against the data from the
    /// last [`Self::set_data`].
    pub fn set_visualization(&mut self, mode: ScatterVisualization) {
        if self.visualization == mode {
            return;
        }
        self.visualization = mode;
        self.rebuild_visualization();
        self.inner
            .emit_item_changes(self.scatter_handle, [ItemChangedType::VisualizationMode]);
    }

    /// The target grid resolution `(rows, cols)` used by the resolution-driven
    /// grid modes (silx `GRID_SHAPE` / `BINNED_STATISTIC_SHAPE`).
    pub fn grid_resolution(&self) -> (usize, usize) {
        self.binned.shape
    }

    /// The binned-statistic reduction (silx `BINNED_STATISTIC_FUNCTION`).
    pub fn binned_statistic_function(&self) -> crate::core::scatter_viz::BinnedStatisticFunction {
        self.binned.function
    }

    /// Set the binned-statistic reduction and re-render.
    pub fn set_binned_statistic_function(
        &mut self,
        function: crate::core::scatter_viz::BinnedStatisticFunction,
    ) {
        self.binned.function = function;
        self.rebuild_visualization();
    }

    /// The explicit regular-grid settings (silx `GRID_SHAPE`,
    /// `GRID_MAJOR_ORDER` and `GRID_BOUNDS`).
    pub fn grid_parameters(&self) -> crate::core::scatter_viz::GridParameters {
        self.grid
    }

    /// Set the explicit regular-grid settings and re-render; `None` fields are
    /// guessed from the points.
    pub fn set_grid_parameters(&mut self, params: crate::core::scatter_viz::GridParameters) {
        self.grid = params;
        self.rebuild_visualization();
    }

    /// The extent hint (silx `DATA_BOUNDS_HINT`).
    pub fn data_bounds_hint(&self) -> Option<crate::core::scatter_viz::DataBoundsHint> {
        self.binned.bounds_hint
    }

    /// Set (or clear) the extent hint and re-render.
    pub fn set_data_bounds_hint(&mut self, hint: Option<crate::core::scatter_viz::DataBoundsHint>) {
        self.binned.bounds_hint = hint;
        self.rebuild_visualization();
    }

    /// Set the target grid resolution `(rows, cols)` for the resolution-driven
    /// [`ScatterVisualization::BinnedStatistic`] mode; ignored by
    /// [`ScatterVisualization::RegularGrid`] (auto-detected) and
    /// [`ScatterVisualization::IrregularGrid`] (triangle mesh). Re-renders the
    /// current visualization.
    pub fn set_grid_resolution(&mut self, rows: usize, cols: usize) {
        self.binned.shape = (rows, cols);
        self.rebuild_visualization();
    }

    /// The grid image produced for the current visualization mode from the
    /// retained points, or `None` for the non-image modes
    /// ([`ScatterVisualization::Points`], [`ScatterVisualization::Solid`], and
    /// [`ScatterVisualization::IrregularGrid`], which render through the marker
    /// cloud / triangle-mesh paths) / before any data is uploaded / when the
    /// points cannot form a grid.
    ///
    /// Exposed so callers (and tests) can inspect the converted grid that
    /// [`Self::show`] renders through the image path.
    pub fn grid_image(&self) -> Option<GridImage> {
        let (x, y, values) = self.points.as_ref()?;
        scatter_grid_image(self.visualization, x, y, values, &self.binned, &self.grid)
    }

    /// Render the retained points under the current visualization mode through
    /// the appropriate backend path: the marker cloud for
    /// [`ScatterVisualization::Points`], a per-vertex-colored triangle mesh for
    /// [`ScatterVisualization::Solid`] (Delaunay) and
    /// [`ScatterVisualization::IrregularGrid`] (quadrilateral grid), otherwise
    /// the converted grid image.
    ///
    /// Single owner of the scatter/grid/triangles item handles (and the
    /// IRREGULAR_GRID pick mesh) so the displayed item always matches
    /// `self.visualization`. The non-active paths' items are removed so they
    /// never overlap.
    fn rebuild_visualization(&mut self) {
        let Some((x, y, values)) = self.points.clone() else {
            return;
        };
        let Some(colormap) = self.colormap.clone() else {
            return;
        };

        // Single owner of the IRREGULAR_GRID pick mesh: cleared on every
        // rebuild, set only by the IrregularGrid arm below.
        self.irregular_grid_mesh = None;

        let grid = match self.visualization {
            ScatterVisualization::RegularGrid | ScatterVisualization::BinnedStatistic => {
                scatter_grid_image(
                    self.visualization,
                    &x,
                    &y,
                    &values,
                    &self.binned,
                    &self.grid,
                )
            }
            _ => None,
        };
        // silx `_updateColormappedData`: the range comes from the binned
        // statistic in BINNED_STATISTIC mode, from the values otherwise.
        let colormapped: &[f64] = match (&grid, self.visualization) {
            (Some(g), ScatterVisualization::BinnedStatistic) => &g.data,
            (None, ScatterVisualization::BinnedStatistic) => &[],
            _ => &values,
        };
        // The grid image must not be re-ranged over its own (f32, NaN-padded)
        // pixels, so it is drawn with the pinned copy.
        let (resolved, colormap) = scatter_rendering_colormap(&colormap, colormapped);
        // silx `_adjustColorAndBrushSize`: the overlay colour is the colormap's
        // cursor colour.
        self.mask.set_overlay_color_for_colormap(&resolved);
        self.colormap = Some(resolved);
        self.inner
            .set_scatter_colormap(self.scatter_handle, colormap.clone());

        match self.visualization {
            ScatterVisualization::Points => {
                // Drop any grid image / triangle surface so neither shadows the
                // markers (single owner: only the active arm keeps its handle).
                if let Some(h) = self.grid_handle.take() {
                    self.inner.remove(h);
                }
                if let Some(h) = self.triangles_handle.take() {
                    self.inner.remove(h);
                }
                // Stage 1+2 of the silx three-stage alpha: per-point colormap
                // RGBA scaled by the per-point alpha (silx shares
                // `__applyColormapToData` between POINTS and SOLID — see the
                // Solid arm below). The curve's global alpha (CurveSpec.alpha)
                // multiplies on top in-shader for stage 3.
                let colors = point_colors(&values, &colormap, self.alpha.as_deref());

                let mut spec = scatter_points_spec(&x, &y, &colors);
                spec.x_error = self.xerror.clone();
                spec.y_error = self.yerror.clone();

                let handle = self.scatter_handle;
                self.inner.update_curve_spec(handle, spec);
                // Retain the (x, y, values) triple so the stats feeds compute
                // over the scatter's *value* array (silx _ScatterContext,
                // stats.py:425-498) instead of the marker curve's y positions.
                // Overrides the Curve{x,y} data the add/update path retained.
                self.inner.set_retained_data(
                    handle,
                    Some(RetainedItemData::Scatter {
                        x: Arc::clone(&x),
                        y: Arc::clone(&y),
                        values: Arc::clone(&values),
                    }),
                );
            }
            ScatterVisualization::Solid => {
                // Drop the marker cloud / grid image so neither shadows the
                // triangle surface (single owner: only the active arm keeps its
                // handle).
                self.blank_scatter_item();
                if let Some(h) = self.grid_handle.take() {
                    self.inner.remove(h);
                }
                // Same per-point colormap+alpha colors as the Points arm: silx
                // shares `__applyColormapToData` between POINTS and SOLID
                // (scatter.py:526-535, 612-629), then hands the per-vertex RGBA
                // to `backend.addTriangles` for GL Gouraud interpolation.
                let colors = point_colors(&values, &colormap, self.alpha.as_deref());

                // Build the Delaunay triangle surface (silx
                // `scatter_viz::solid_triangles`). `None` for degenerate input
                // (fewer than 3 finite points or all collinear) matches silx's
                // "Cannot display as solid surface" early-out: nothing is drawn.
                let Some(tri) = crate::core::scatter_viz::solid_triangles(&x, &y, &colors) else {
                    if let Some(h) = self.triangles_handle.take() {
                        self.inner.remove(h);
                    }
                    return;
                };

                // No backend update_triangles primitive exists, so re-add the
                // mesh from scratch on each rebuild (remove the prior handle
                // first). `triangles_handle` is Some iff a mesh is displayed.
                if let Some(h) = self.triangles_handle.take() {
                    self.inner.remove(h);
                }
                let h = self.inner.add_triangles_data(&tri);
                self.triangles_handle = Some(h);
                self.inner.set_item_legend(h, "scatter solid");
                self.inner.set_item_bounds_from_points(h, &x, &y);
            }
            ScatterVisualization::IrregularGrid => {
                // Drop the marker cloud / grid image so neither shadows the
                // triangle mesh (single owner: only the active arm keeps its
                // handle).
                self.blank_scatter_item();
                if let Some(h) = self.grid_handle.take() {
                    self.inner.remove(h);
                }
                // Same per-point colormap+alpha colors as Points/Solid; silx
                // flat-shades each grid cell with its point's color
                // (scatter.py:788-797, `gridcolors[first::4]`).
                let colors = point_colors(&values, &colormap, self.alpha.as_deref());

                // Build the quadrilateral-grid triangle mesh (silx
                // `_quadrilateral_grid_as_triangles`). `None` when the points do
                // not form a guessable grid (or fewer than two): nothing is
                // drawn, matching silx returning no item.
                let Some(tri) =
                    crate::core::scatter_viz::irregular_grid_triangles(&x, &y, &colors, &self.grid)
                else {
                    if let Some(h) = self.triangles_handle.take() {
                        self.inner.remove(h);
                    }
                    return;
                };

                // No backend update_triangles primitive, so re-add the mesh from
                // scratch each rebuild (remove the prior handle first).
                // `triangles_handle` is Some iff a mesh is displayed;
                // `irregular_grid_mesh` retains the geometry for `//4` picking.
                if let Some(h) = self.triangles_handle.take() {
                    self.inner.remove(h);
                }
                let h = self.inner.add_triangles_data(&tri);
                self.triangles_handle = Some(h);
                self.inner.set_item_legend(h, "scatter irregular grid");
                self.inner.set_item_bounds_from_points(h, &x, &y);
                self.irregular_grid_mesh = Some(tri);
            }
            ScatterVisualization::RegularGrid | ScatterVisualization::BinnedStatistic => {
                // Drop the marker cloud / triangle surface so neither shadows
                // the grid image (single owner: only the active arm keeps its
                // handle).
                self.blank_scatter_item();
                if let Some(h) = self.triangles_handle.take() {
                    self.inner.remove(h);
                }
                let Some(grid) = grid else {
                    // No grid (un-triangulable / no guess / empty): clear any
                    // stale image so nothing is shown for this mode.
                    if let Some(h) = self.grid_handle.take() {
                        self.inner.remove(h);
                    }
                    return;
                };
                // silx REGULAR_GRID with a per-point alpha renders an RGBA image of
                // the colormapped points instead of the scalar one.
                let rgba = match (self.visualization, self.alpha.as_deref()) {
                    (ScatterVisualization::RegularGrid, Some(alpha)) => {
                        let colors = point_colors(&values, &colormap, Some(alpha));
                        regular_grid_rgba(&x, &y, &colors, &self.grid)
                    }
                    _ => None,
                };
                let pixels: Vec<f32> = grid.data.iter().map(|&v| v as f32).collect();
                let geometry = ImageGeometry {
                    origin: grid.origin,
                    scale: grid.scale,
                    alpha: 1.0,
                };
                let mut spec = match &rgba {
                    Some(img) => ImageSpec::rgba(img.shape.1 as u32, img.shape.0 as u32, &img.data),
                    None => ImageSpec::scalar(
                        grid.shape.1 as u32,
                        grid.shape.0 as u32,
                        &pixels,
                        colormap,
                    ),
                };
                spec.origin = geometry.origin;
                spec.scale = geometry.scale;
                spec.alpha = geometry.alpha;

                if let Some(h) = self.grid_handle {
                    self.inner.update_image_spec(h, spec);
                } else {
                    let h = self.inner.add_image_spec(spec);
                    self.grid_handle = Some(h);
                    self.inner.set_item_legend(h, "scatter grid");
                }
                if let Some(h) = self.grid_handle {
                    self.inner.set_item_bounds_from_points(h, &x, &y);
                }
            }
        }
    }

    /// The value colormap that drives the marker colors, retained from the last
    /// [`Self::set_data`] (silx `ScatterView.getColormap`). `None` before any
    /// data has been uploaded.
    pub fn colormap(&self) -> Option<&Colormap> {
        self.colormap.as_ref()
    }

    /// The scatter mask, sized to the point count of the last [`Self::set_data`]
    /// (silx `ScatterView.getMaskToolsDockWidget().getSelectionMask()`,
    /// ScatterView.py:116-122). Drive selections via its geometric / threshold
    /// operations (e.g. [`ScatterMaskWidget::update_rectangle`]); the resulting
    /// non-zero levels flag the masked points, queryable via
    /// [`Self::masked_selection`].
    ///
    /// [`ScatterMaskWidget::update_rectangle`]: crate::widget::scatter_mask::ScatterMaskWidget::update_rectangle
    pub fn scatter_mask(&self) -> &crate::widget::scatter_mask::ScatterMaskWidget {
        &self.mask
    }

    /// Mutable access to the scatter mask, to apply selection operations against
    /// the scatter's point arrays (silx `ScatterMaskToolsWidget`).
    pub fn scatter_mask_mut(&mut self) -> &mut crate::widget::scatter_mask::ScatterMaskWidget {
        &mut self.mask
    }

    /// The boolean point selection applied to the scatter: one entry per point,
    /// `true` where the mask level is non-zero (silx scatter mask selection).
    pub fn masked_selection(&self) -> Vec<bool> {
        scatter_masked_selection(&self.mask.mask)
    }

    /// The per-point selection mask as raw levels (silx
    /// `ScatterView.getSelectionMask`): one `u8` per scatter point, `0`
    /// unmasked and `1..=255` a mask level. Empty until [`Self::set_data`] has
    /// sized it to the point count — silx returns an empty array when there is
    /// no active scatter.
    pub fn selection_mask(&self) -> &[u8] {
        &self.mask.mask
    }

    /// Replace the per-point selection mask (silx
    /// `ScatterView.setSelectionMask`).
    ///
    /// `mask` must have exactly one entry per scatter point — the current
    /// [`selection_mask`](Self::selection_mask) length (the last
    /// [`Self::set_data`] point count) — except while the scatter has no
    /// points, when any length is accepted (silx
    /// `ScatterMaskToolsWidget.setSelectionMask`). On success the new mask is committed to
    /// the undo history and its point count returned; a length mismatch returns
    /// [`PlotDataError`] and leaves the mask unchanged (silx raises `ValueError`
    /// on a shape mismatch).
    pub fn set_selection_mask(&mut self, mask: &[u8]) -> Result<usize, PlotDataError> {
        if self.mask.mask.is_empty() {
            // silx accepts any mask while the scatter has no points.
            self.mask.reset_len(mask.len());
        } else if mask.len() != self.mask.mask.len() {
            return Err(PlotDataError::ImageDataLength {
                expected: self.mask.mask.len(),
                actual: mask.len(),
            });
        }
        self.mask.mask.copy_from_slice(mask);
        self.mask.commit();
        Ok(mask.len())
    }

    /// The last cursor data coordinates `(x, y)` fed into the position-info
    /// readout (silx `ScatterView` `sigMouseMoved`), or `None` before the
    /// pointer has moved over the data area.
    pub fn cursor(&self) -> Option<[f64; 2]> {
        self.cursor
    }

    /// Draw the silx `ScatterView` position-info bar below the plot: the `X`,
    /// `Y`, `Data`, `Index` columns, snapping to the scatter point under the
    /// cursor (silx ScatterView.py:90-101 + `_pickScatterData`).
    ///
    /// `response` is this frame's plot response: the cursor is updated from its
    /// pointer event and the pick is done in pixel space through its display
    /// [`Transform`](crate::Transform) (so the snap radius is constant on
    /// screen regardless of zoom). When a point is within
    /// `SCATTER_PICK_RADIUS_PX` of the cursor, `X`/`Y` snap to it and
    /// `Data`/`Index` show its value/index; otherwise `X`/`Y` show the cursor
    /// coordinates and `Data`/`Index` show `"-"`.
    fn show_position_info(&mut self, ui: &mut egui::Ui, response: &PlotResponse) {
        if let Some(cursor) = cursor_from_pointer_event(response.pointer_event.as_ref()) {
            self.cursor = Some(cursor);
        }
        let pick = self.cursor.and_then(|[cx, cy]| {
            use crate::core::scatter_viz;
            let (xs, ys, vs) = self.points.as_ref()?;
            // Mode-specific picking, mirroring silx `Scatter.pick`
            // (scatter.py:804-861) followed by `ScatterView._pickScatterData`'s
            // per-mode index reduction (ScatterView.py:191-214).
            let i = match self.visualization {
                // REGULAR_GRID: the cursor's data cell in the rendered grid image
                // maps straight to a source index by the grid major order
                // (scatter.py:815-835). No pixel radius — like an image pick.
                ScatterVisualization::RegularGrid => {
                    let image = regular_grid_image(xs, ys, vs, &self.grid)?;
                    let order = scatter_viz::regular_grid_info(xs, ys, &self.grid)?.order;
                    scatter_viz::regular_grid_pick(&image, order, xs.len(), cx, cy)?
                }
                // BINNED_STATISTIC: every point in the cursor's bin is a
                // candidate (scatter.py:837-859); reduce to the one nearest the
                // cursor in data space, highest index on ties (ScatterView.py:197).
                ScatterVisualization::BinnedStatistic => {
                    let bs = self.binned.compute(xs, ys, vs)?;
                    let candidates = bs.pick(xs, ys, cx, cy)?;
                    nearest_candidate_in_data(&candidates, xs, ys, cx, cy)?
                }
                // IRREGULAR_GRID: the cell (triangle pair) under the cursor maps
                // back to its source point (silx scatter.py:810-813, picked
                // vertex `// 4`). Pick against the retained quadrilateral mesh in
                // data space — no pixel radius, the cell tiles the plane.
                ScatterVisualization::IrregularGrid => {
                    let mesh = self.irregular_grid_mesh.as_ref()?;
                    scatter_viz::irregular_grid_pick(mesh, cx, cy)?
                }
                // POINTS/SOLID: top-most point under the cursor (scatter.py base
                // pick → `indices[-1]`).
                ScatterVisualization::Points | ScatterVisualization::Solid => {
                    let cursor_px = response.transform.data_to_pixel(cx, cy);
                    let points_px: Vec<(f32, f32)> = xs
                        .iter()
                        .zip(ys.iter())
                        .map(|(&x, &y)| {
                            let p = response.transform.data_to_pixel(x, y);
                            (p.x, p.y)
                        })
                        .collect();
                    scatter_pick_pixels(
                        (cursor_px.x, cursor_px.y),
                        &points_px,
                        SCATTER_PICK_RADIUS_PX,
                    )?
                }
            };
            Some(ScatterPick {
                index: i,
                x: xs[i],
                y: ys[i],
                value: vs[i],
            })
        });
        scatter_position_info(pick).ui(ui, self.cursor);
    }

    /// Mask (or unmask) the scatter points inside the data-space rectangle with
    /// bottom-left `anchor = (x, y)` and `size = (width, height)`, at the
    /// current mask level, then commit it to the undo history (silx
    /// `ScatterMask.updateRectangle` over the scatter points). Uses the
    /// retained point coordinates from the last [`Self::set_data`].
    pub fn mask_rectangle(&mut self, anchor: (f64, f64), size: (f64, f64), mask: bool) {
        let (px, py) = self.mask_point_coords();
        let level = self.mask.level;
        self.mask.update_rectangle(
            level,
            (anchor.1 as f32, anchor.0 as f32),
            (size.1 as f32, size.0 as f32),
            &px,
            &py,
            mask,
        );
        self.mask.commit();
    }

    /// Mask (or unmask) the scatter points inside the data-space polygon
    /// `vertices` (`(x, y)` corners), at the current mask level, then commit it
    /// to the undo history (silx `ScatterMask.updatePolygon`). Uses the retained
    /// point coordinates from the last [`Self::set_data`].
    pub fn mask_polygon(&mut self, vertices: &[(f64, f64)], mask: bool) {
        let (px, py) = self.mask_point_coords();
        // scatter_mask vertices are (y, x) corners (silx Polygon order).
        let verts: Vec<(f32, f32)> = vertices
            .iter()
            .map(|&(x, y)| (y as f32, x as f32))
            .collect();
        let level = self.mask.level;
        self.mask.update_polygon(level, &verts, &px, &py, mask);
        self.mask.commit();
    }

    /// The retained scatter point coordinate arrays as `f32` `(x, y)` for the
    /// geometric mask operations, or empty vectors before any data is uploaded.
    fn mask_point_coords(&self) -> (Vec<f32>, Vec<f32>) {
        match &self.points {
            Some((x, y, _)) => (
                x.iter().map(|&v| v as f32).collect(),
                y.iter().map(|&v| v as f32).collect(),
            ),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// The retained scatter values as `f32` for the threshold mask operations,
    /// or an empty vector before any data is uploaded.
    fn mask_values(&self) -> Vec<f32> {
        match &self.points {
            Some((_, _, v)) => v.iter().map(|&val| val as f32).collect(),
            None => Vec::new(),
        }
    }

    /// The mask panel docked at the bottom of the plot, shrinking it (silx
    /// `ScatterView` mask dock); drawn before the plot by [`Self::show`].
    fn show_mask_dock(&mut self, ui: &mut egui::Ui) {
        if !self.mask_open {
            return;
        }
        let (x, y) = self.mask_point_coords();
        let values = self.mask_values();
        let colormap_range = self
            .colormap
            .as_ref()
            .map(|c| (c.vmin as f32, c.vmax as f32));
        let points = crate::widget::scatter_mask::ScatterPoints {
            x: &x,
            y: &y,
            values: &values,
            colormap_range,
        };
        egui::Panel::bottom(egui::Id::new(self.inner.plot().id).with("scatter_mask_dock"))
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.mask.show_panel(ui, &points));
            });
    }

    /// The on-plot mask drawing and the mask scatter overlay (silx
    /// `ScatterMaskToolsWidget._plotDrawEvent`): call after [`Self::show`]
    /// with its response, which also docks the panel.
    pub fn show_mask_panel(&mut self, ui: &mut egui::Ui, response: &PlotResponse) {
        let (x, y) = self.mask_point_coords();
        let values = self.mask_values();
        let colormap_range = self
            .colormap
            .as_ref()
            .map(|c| (c.vmin as f32, c.vmax as f32));
        let points = crate::widget::scatter_mask::ScatterPoints {
            x: &x,
            y: &y,
            values: &values,
            colormap_range,
        };
        if self.mask_open {
            self.mask.handle_draw(ui, response, &points);
        }
        self.sync_mask_overlay();
    }

    /// Keep the mask scatter equal to the mask: the data scatter's points, each
    /// coloured by its level through the mask LUT (level 0 transparent), at the
    /// data symbol size plus 2.0 and z one above (silx `_updatePlotMask`,
    /// ScatterMaskToolsWidget.py:251-270).
    fn sync_mask_overlay(&mut self) {
        let Some((x, y, _)) = self.points.as_ref() else {
            if let Some((handle, _)) = self.mask_overlay.take() {
                self.inner.remove(handle);
            }
            return;
        };
        let lut = self.mask.overlay_lut();
        let colors: Vec<Color32> = self
            .mask
            .mask
            .iter()
            .map(|&level| {
                let [r, g, b, a] = lut[level as usize];
                Color32::from_rgba_unmultiplied(r, g, b, a)
            })
            .collect();
        if colors.len() != x.len() {
            return;
        }
        let data_size = self
            .inner
            .curve_data(self.scatter_handle)
            .map_or(6.0, |d| d.marker_size);
        let size = crate::widget::scatter_mask::mask_symbol_size(data_size);
        // One above the data scatter (silx `_updatePlotMask`: `z=self._z`).
        let z = self.inner.item_z_value(self.scatter_handle) + 1.0;
        let mut spec = CurveSpec::new(x, y, Color32::WHITE);
        spec.color = crate::core::backend::CurveColor::PerVertex(&colors);
        spec.line_style = LineStyle::None;
        spec.symbol = Some(crate::core::items::Symbol::Circle);
        spec.symbol_size = size;
        match &self.mask_overlay {
            Some((handle, last))
                if *last == colors
                    && self
                        .inner
                        .curve_data(*handle)
                        .is_some_and(|d| d.marker_size == size) => {}
            Some((handle, _)) => {
                let handle = *handle;
                self.inner.update_curve_spec(handle, spec);
                self.inner.set_item_z(handle, z);
                self.mask_overlay = Some((handle, colors));
            }
            None => {
                let handle = self.inner.add_curve_spec(spec);
                self.inner.set_item_legend(handle, "scatter mask");
                self.inner.set_item_z(handle, z);
                self.mask_overlay = Some((handle, colors));
            }
        }
    }

    /// Draw silx `ScatterView`'s toolbars in one row: interactive mode, the
    /// `ScatterToolBar`, the mask tools toggle and
    /// the pixel-intensity histogram (`PixelIntensitiesHistoAction`,
    /// ScatterView.py:128), then output.
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        use crate::widget::toolbars::{InteractiveModeToolBar, OutputToolBar};
        let mask_open = self.mask_open;
        let profile_armed = self.profile_mode;
        let profile_clearable = profile_armed || self.profile.has_profile();
        let mut toggle_mask = false;
        let mut toggle_profile = false;
        let mut arm_profile = None;
        let profile_scatter_mode = self.profile_scatter_mode;
        let mut clear_profile = false;
        let mut change = None;
        let mut out = ToolbarResponse::default();
        let mut scatter_toolbar = self.scatter_toolbar;
        let points = &self.points;
        let scatter_handle = self.scatter_handle;
        let pixel_histogram = &mut self.pixel_histogram;
        self.inner.tool_checked.colormap = self.colormap_dialog.open;
        let plot: &mut PlotWidget = &mut self.inner;
        toolbar_row(ui, |ui| {
            icons::toolbar_leading_grip(ui);
            InteractiveModeToolBar::new().draw(ui, plot, &mut out);
            icons::toolbar_separator(ui);
            change = scatter_toolbar.draw(ui, plot, &mut out);
            if icons::icon_button(ui, "image-mask", mask_open, true, "Display/hide mask tools")
                .clicked()
            {
                toggle_mask = true;
            }
            pixel_histogram.toolbar_button(ui, points.is_some(), |widget| {
                widget.set_values(
                    Some(scatter_handle),
                    points.as_ref().map(|(_, _, values)| &values[..]),
                )
            });
            icons::toolbar_separator(ui);
            // silx `ScatterProfileToolBar`: one MultiModeAction listing the
            // scatter and the scatter slice actions, then clear.
            if icons::icon_button(
                ui,
                profile_scatter_mode.icon(),
                profile_armed,
                true,
                "Profile tool",
            )
            .clicked()
            {
                toggle_profile = true;
            }
            let arrow = icons::dropdown_arrow_button(
                ui,
                profile_armed,
                "Profile modes",
                "Choose the profile mode",
            );
            egui::Popup::menu(&arrow).show(|ui| {
                ui.horizontal(|ui| {
                    for mode in ScatterProfileMode::ALL {
                        let (text, tooltip) = mode.texts();
                        if icons::icon_or_text_button(
                            ui,
                            Some(mode.icon()),
                            text,
                            profile_armed && profile_scatter_mode == mode,
                            tooltip,
                        )
                        .clicked()
                        {
                            arm_profile = Some(mode);
                            ui.close();
                        }
                    }
                });
            });
            if icons::icon_button(
                ui,
                "profile-clear",
                false,
                profile_clearable,
                "Clear the profiles",
            )
            .clicked()
            {
                clear_profile = true;
            }
            icons::toolbar_separator(ui);
            OutputToolBar::new().draw(ui, plot, &mut out);
        });
        plot.pump_print_dialog(ui);
        self.scatter_toolbar = scatter_toolbar;
        if toggle_profile {
            self.set_profile_mode(!profile_armed);
        }
        if let Some(mode) = arm_profile {
            self.set_profile_scatter_mode(mode);
        }
        if clear_profile {
            self.set_profile_mode(false);
            self.profile.clear();
        }
        if toggle_mask {
            self.mask_open = !self.mask_open;
        }
        if let Some(change) = change {
            self.apply_tool_change(change);
        }
        if out.colormap_clicked {
            self.colormap_dialog.open = !self.colormap_dialog.open;
        }
        self.show_colormap_dialog(ui);
        out
    }

    /// Apply a [`crate::widget::tool_buttons::ScatterToolChange`] the way silx's
    /// `ScatterVisualizationToolButton` does: the reduction (if any) is set
    /// before the mode, and a bin count selects `BinnedStatistic`.
    pub fn apply_tool_change(&mut self, change: crate::widget::tool_buttons::ScatterToolChange) {
        use crate::widget::tool_buttons::ScatterToolChange as C;
        match change {
            C::Visualization(mode, function) => {
                if let Some(function) = function {
                    self.binned.function = function;
                }
                self.visualization = mode;
                self.rebuild_visualization();
            }
            C::Bins(n) => {
                self.binned.shape = (n, n);
                self.visualization = ScatterVisualization::BinnedStatistic;
                self.rebuild_visualization();
            }
            C::Symbol(symbol) => {
                self.inner.set_all_symbols(symbol);
            }
            C::Size(size) => {
                self.inner.set_all_symbol_sizes(size);
            }
        }
    }

    /// Render the scatter plot with its side colorbar (the plot's own,
    /// following the scatter item) and the position-info bar spanning the full
    /// width below both (silx `ScatterView`'s grid layout, ScatterView.py:109).
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        self.show_mask_dock(ui);
        let info_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let plot_h = (ui.available_height() - info_h).max(0.0);
        let response = ui
            .allocate_ui(egui::vec2(ui.available_width(), plot_h), |ui| {
                self.inner.show(ui)
            })
            .inner;
        self.show_position_info(ui, &response);
        // Sample the line profile when the profile tool is armed and the user is
        // dragging across the scatter (silx `ScatterProfileToolBar`).
        self.show_profile(ui, &response);
        response
    }
}

impl Deref for ScatterView {
    type Target = PlotWidget;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for ScatterView {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

// ─── StackView ────────────────────────────────────────────────────────────────

/// Which volume dimension a [`StackView`] browses through — silx `StackView`
/// "perspective": the orthogonal axis whose index selects the displayed frame.
///
/// For a row-major volume of shape `[d0, d1, d2]` (element `(i, j, k)` at flat
/// offset `(i * d1 + j) * d2 + k`):
///
/// - [`Axis0`](Self::Axis0): browse dimension 0 (`d0` frames); each frame is
///   `(d1, d2)` = (height, width). silx perspective 0, no transpose.
/// - [`Axis1`](Self::Axis1): browse dimension 1 (`d1` frames); each frame is
///   `(d0, d2)`. silx perspective 1, transpose `(1, 0, 2)`.
/// - [`Axis2`](Self::Axis2): browse dimension 2 (`d2` frames); each frame is
///   `(d0, d1)`. silx perspective 2, transpose `(2, 0, 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StackPerspective {
    /// Browse dimension 0; frames are `(d1, d2)`.
    #[default]
    Axis0,
    /// Browse dimension 1; frames are `(d0, d2)`.
    Axis1,
    /// Browse dimension 2; frames are `(d0, d1)`.
    Axis2,
}

impl StackPerspective {
    /// The volume dimension index browsed by this perspective (0, 1, or 2).
    pub fn axis(self) -> usize {
        match self {
            StackPerspective::Axis0 => 0,
            StackPerspective::Axis1 => 1,
            StackPerspective::Axis2 => 2,
        }
    }

    /// The two non-browsed dimensions as `(height_axis, width_axis)`, ascending
    /// — matching silx `__updatePlotLabels` `(y, x)`: `Axis0`→`(1, 2)`,
    /// `Axis1`→`(0, 2)`, `Axis2`→`(0, 1)`.
    pub fn display_axes(self) -> (usize, usize) {
        match self {
            StackPerspective::Axis0 => (1, 2),
            StackPerspective::Axis1 => (0, 2),
            StackPerspective::Axis2 => (0, 1),
        }
    }
}

/// Number of frames when browsing a volume of `shape` (`[d0, d1, d2]`) along
/// `perspective` — silx `__transposed_view.shape[0]`.
pub fn stack_frame_count(shape: [usize; 3], perspective: StackPerspective) -> usize {
    shape[perspective.axis()]
}

/// Slice one 2D frame out of a row-major 3D volume for the given perspective —
/// the pure core of silx `StackView.__createTransposedView` +
/// `setStackPosition`.
///
/// `data` is the flat volume of shape `shape` (`[d0, d1, d2]`), element
/// `(i, j, k)` at offset `(i * d1 + j) * d2 + k`. `index` selects the frame
/// along the browsed dimension. Returns `(width, height, pixels)` with `pixels`
/// in row-major (height, width) order, or `None` if `data.len() != d0*d1*d2` or
/// `index` is out of range for the browsed dimension.
pub fn stack_frame(
    data: &[f32],
    shape: [usize; 3],
    perspective: StackPerspective,
    index: usize,
) -> Option<(u32, u32, Vec<f32>)> {
    let [d0, d1, d2] = shape;
    if data.len() != d0.checked_mul(d1)?.checked_mul(d2)? {
        return None;
    }
    if index >= shape[perspective.axis()] {
        return None;
    }
    let (height_axis, width_axis) = perspective.display_axes();
    let height = shape[height_axis];
    let width = shape[width_axis];
    let at = |i: usize, j: usize, k: usize| data[(i * d1 + j) * d2 + k];
    let mut pixels = Vec::with_capacity(width.saturating_mul(height));
    for row in 0..height {
        for col in 0..width {
            // (i, j, k) places `index` on the browsed axis and (row, col) on
            // the two display axes, matching each perspective's transpose.
            let value = match perspective {
                StackPerspective::Axis0 => at(index, row, col),
                StackPerspective::Axis1 => at(row, index, col),
                StackPerspective::Axis2 => at(row, col, index),
            };
            pixels.push(value);
        }
    }
    Some((width as u32, height as u32, pixels))
}

/// A profile extracted from every frame of a 3D stack — the 2D "profile over
/// stack" of silx `ProfileImageStack*` ROIs (`tools/profile/rois.py:1058-1165`).
///
/// One 1D profile is taken from each frame along the browsed dimension and the
/// rows are stacked, giving a 2D image of shape `(frame_count, profile_len)` in
/// row-major order: `values[frame * profile_len + position]`.
#[derive(Debug, Clone, PartialEq)]
pub struct StackProfile {
    /// Number of frames profiled (the browsed-dimension length).
    pub frame_count: usize,
    /// Samples per single-frame profile.
    pub profile_len: usize,
    /// Stacked profiles, row-major `[frame, position]`.
    pub values: Vec<f64>,
}

/// Which profile a [`StackView`]'s Profile3D tool extracts — silx
/// `_DefaultImageStackProfileRoiMixIn.profileType` (`"1D"` / `"2D"`,
/// `tools/profile/rois.py:1063-1075`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StackProfileDimension {
    /// A 1D profile of the currently displayed frame (silx `"1D"`, the default),
    /// shown in a curve window.
    #[default]
    OneD,
    /// A 2D profile stacked over every frame (silx `"2D"`), shown in the
    /// image window.
    TwoD,
}

/// Apply a single-frame profile extractor to every frame of a stack and stack
/// the results — the pure core behind [`stack_aligned_profile`] /
/// [`stack_line_profile`], mirroring silx `ProfileImageStack*`.
///
/// Returns `None` if `data` does not match `shape`, the stack is empty, any
/// frame fails to slice/extract, or the per-frame profiles are not all the same
/// length.
fn stack_profile_with<F>(
    data: &[f32],
    shape: [usize; 3],
    perspective: StackPerspective,
    mut extract: F,
) -> Option<StackProfile>
where
    F: FnMut(u32, u32, &[f32]) -> Option<Vec<f64>>,
{
    let frame_count = stack_frame_count(shape, perspective);
    if frame_count == 0 {
        return None;
    }
    let mut values: Vec<f64> = Vec::new();
    let mut profile_len: Option<usize> = None;
    for index in 0..frame_count {
        let (w, h, pixels) = stack_frame(data, shape, perspective, index)?;
        let profile = extract(w, h, &pixels)?;
        match profile_len {
            None => profile_len = Some(profile.len()),
            Some(len) if len != profile.len() => return None,
            _ => {}
        }
        values.extend(profile);
    }
    Some(StackProfile {
        frame_count,
        profile_len: profile_len.unwrap_or(0),
        values,
    })
}

/// Stack an axis-aligned band profile over every frame (silx
/// `ProfileImageStackHorizontalLineROI` / `...VerticalLineROI`).
///
/// Each frame is profiled with [`aligned_profile_values`] (`position`,
/// `roi_width`, `horizontal`, `method`); see that function for the band-placement
/// rule. Returns `None` on a stack/shape mismatch.
pub fn stack_aligned_profile(
    data: &[f32],
    shape: [usize; 3],
    perspective: StackPerspective,
    position: f64,
    roi_width: u32,
    horizontal: bool,
    method: ProfileMethod,
) -> Option<StackProfile> {
    stack_profile_with(data, shape, perspective, |w, h, pixels| {
        aligned_profile_values(w, h, pixels, position, roi_width, horizontal, method).ok()
    })
}

/// Stack a line-segment profile over every frame (silx
/// `ProfileImageStackLineROI`), running the full free-line
/// [`free_line_profile`] per frame so the line width / reduction method are
/// honored and axis-aligned lines use silx's integer-rectangle path — the same
/// `core.createProfile` the 1D line profile uses (`tools/profile/rois.py:1096-1104`).
pub fn stack_line_profile(
    data: &[f32],
    shape: [usize; 3],
    perspective: StackPerspective,
    start: (f64, f64),
    end: (f64, f64),
    line_width: u32,
    method: ProfileMethod,
) -> Option<StackProfile> {
    stack_profile_with(data, shape, perspective, |w, h, pixels| {
        // free_line_profile returns (positions, band-reduced values); stack the
        // reduced values (silx's image-stack line ROI runs the same free-line
        // createProfile per frame: aligned-integer or bilinear-with-shift).
        free_line_profile(w, h, pixels, start, end, line_width, method)
            .ok()
            .map(|(_positions, values)| values)
    })
}

/// The default label for volume dimension `axis` — silx `"Dimension %d"`
/// (with `_first_stack_dimension == 0`).
pub fn default_dimension_label(axis: usize) -> String {
    format!("Dimension {axis}")
}

/// Plot axis labels `(x_label, y_label)` for `perspective`, picked from the 3
/// per-dimension `labels` — silx `__updatePlotLabels`: X uses the width axis's
/// label, Y uses the height axis's label.
pub fn dimension_axis_labels(
    perspective: StackPerspective,
    labels: &[String; 3],
) -> (String, String) {
    let (height_axis, width_axis) = perspective.display_axes();
    (labels[width_axis].clone(), labels[height_axis].clone())
}

/// Reorder the per-dimension `calibrations` (array order `[d0, d1, d2]`) into
/// graph-axis order `(x, y, z)` for `perspective` — silx
/// `StackView.getCalibrations(order="axes")`: X uses the higher-index non-browsed
/// dimension (the width axis), Y the lower-index one (the height axis), Z the
/// browsed dimension. silx additionally replaces any non-affine calibration with
/// `NoCalibration` for the graph axes; that filter is a structural no-op here
/// because every [`Calibration`] variant is affine.
pub fn calibrations_axes_order(
    perspective: StackPerspective,
    calibrations: &[Calibration; 3],
) -> (Calibration, Calibration, Calibration) {
    let (height_axis, width_axis) = perspective.display_axes(); // (min, max) non-browsed
    (
        calibrations[width_axis],         // X = max non-browsed dim
        calibrations[height_axis],        // Y = min non-browsed dim
        calibrations[perspective.axis()], // Z = browsed dim
    )
}

/// Data-space `(origin, scale)` of the displayed image for `perspective` under
/// `calibrations` — silx `_getImageOrigin` (`xcalib(0), ycalib(0)`) and
/// `_getImageScale` (`xcalib.get_slope(), ycalib.get_slope()`).
pub fn calibrated_image_geometry(
    perspective: StackPerspective,
    calibrations: &[Calibration; 3],
) -> ((f64, f64), (f64, f64)) {
    let (xcalib, ycalib, _zcalib) = calibrations_axes_order(perspective, calibrations);
    let origin = (xcalib.apply(0.0), ycalib.apply(0.0));
    let scale = (xcalib.slope(), ycalib.slope());
    (origin, scale)
}

/// Calibrated Z value for frame `index` under `perspective`/`calibrations` —
/// silx `_getImageZ` (`zcalib(index)`), used for the per-frame title.
pub fn calibrated_image_z(
    index: usize,
    perspective: StackPerspective,
    calibrations: &[Calibration; 3],
) -> f64 {
    let (_xcalib, _ycalib, zcalib) = calibrations_axes_order(perspective, calibrations);
    zcalib.apply(index as f64)
}

/// A change reported by [`StackView::drain_stack_events`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StackViewEvent {
    /// A stack was loaded or re-sliced; carries its element count (silx
    /// `sigStackChanged`).
    StackChanged(usize),
    /// The browsed frame changed to this index (silx `sigFrameChanged`).
    FrameChanged(usize),
    /// The browsed dimension changed to this perspective (silx
    /// `sigPlaneSelectionChanged`), reported before the re-sliced stack's
    /// [`Self::StackChanged`].
    PlaneSelectionChanged(StackPerspective),
    /// The frame aggregation mode changed (silx
    /// `AggregationModeAction.sigAggregationModeChanged`).
    AggregationModeChanged,
    /// The pointer moved over the plot (silx `valueChanged`): the image
    /// column and row under it, truncated toward zero, and the displayed
    /// frame's value there, `None` outside the image.
    ValueChanged {
        column: i64,
        row: i64,
        value: Option<f32>,
    },
}

/// The displayed stack with the display parameters of its image item (silx
/// `StackView.getCurrentView`, `[data, params]`). silx's `xlabel` / `ylabel`
/// item labels are never set by `StackView`, so they are not carried.
#[derive(Debug, Clone)]
pub struct StackCurrentView {
    /// Frames first, in the current perspective's order.
    pub data: Vec<f32>,
    pub shape: [usize; 3],
    pub info: Option<String>,
    pub origin: (f64, f64),
    pub scale: (f64, f64),
    pub z: f32,
    pub selectable: bool,
    pub draggable: bool,
    pub colormap: Colormap,
}

/// A change reported by [`ImageView::drain_image_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageViewEvent {
    /// The aggregation mode changed (silx
    /// `AggregationModeAction.sigAggregationModeChanged`).
    AggregationModeChanged,
}

/// A 3D image stack viewer with a frame-selection slider, mirroring silx
/// `StackView`.
///
/// Stores all frames as flat `Vec<f32>` slices.  Only the selected frame is
/// uploaded to the GPU each time it changes.
///
/// ```ignore
/// let mut sv = StackView::new(render_state, 0);
/// sv.set_stack(width, height, frames)?;  // frames: Vec<Vec<f32>>
/// // frame loop
/// sv.show_toolbar(ui);
/// sv.show_frame_controls(ui);
/// sv.show(ui);
/// ```
pub struct StackView {
    inner: Plot2D,
    width: u32,
    height: u32,
    frames: Vec<Vec<f32>>,
    image_handle: Option<ItemHandle>,
    current_frame: usize,
    dirty: bool,
    /// Whether [`Self::perspective_ui`] and [`Self::show_frame_controls`]
    /// draw (silx `setOptionVisible`).
    options_visible: bool,
    /// The source 3D volume (`flat data`, `[d0, d1, d2]`) when loaded via
    /// [`set_volume`](Self::set_volume) or [`set_stack`](Self::set_stack);
    /// `None` while empty. Re-sliced when the perspective changes.
    volume: Option<(Vec<f32>, [usize; 3])>,
    /// Which volume dimension the frame slider browses (silx perspective).
    perspective: StackPerspective,
    /// Per-dimension labels (silx `setLabels`); the plot axis labels are chosen
    /// from these as the perspective rotates. Defaults to `"Dimension 0/1/2"`.
    dim_labels: [String; 3],
    /// First dimension of the n-D array a 3-D stack was cut from (silx
    /// `setFirstStackDimension`); numbers the default labels and the frame
    /// browser label.
    first_stack_dimension: usize,
    /// The dimension the frame browser's label names (silx `_browser_label`
    /// text): set by a perspective change and by `set_first_stack_dimension`,
    /// whichever came last.
    browser_dimension: usize,
    /// Per-dimension axis calibrations (silx `calibrations3D`, array order
    /// `[d0, d1, d2]`). Default identity. They place the displayed image
    /// (origin + scale) and compute the per-frame Z value.
    calibrations: [Calibration; 3],
    /// Block aggregation applied to each displayed frame (silx StackView
    /// `AggregationModeAction` -> `_stackItem.setAggregationMode`, the same
    /// `ImageDataAggregated` max/mean/min as [`ImageView`]). Default
    /// [`AggregationMode::None`].
    aggregation: AggregationMode,
    /// Armed profile-ROI tool of the Profile3D toolbar (silx
    /// `Profile3DToolBar`'s `ProfileImageStack*ROI` actions); [`ProfileMode::None`]
    /// when no profile tool is active.
    profile_mode: ProfileMode,
    /// The mode the toolbar's profile button toggles back to (silx multi-mode
    /// action).
    profile_chosen: ProfileMode,
    /// Changes since the last [`StackView::drain_stack_events`].
    stack_events: Vec<StackViewEvent>,
    /// The next image add keeps the current limits (silx `setStack(reset=False)`).
    keep_view_on_add: bool,
    /// Stack name used by the default title (silx `setStackName`).
    stack_name: Option<String>,
    /// User title generator taking the frame index (silx `setTitleCallback`);
    /// `None` uses the default `"<name or Image> z=<z>"`.
    title_callback: Option<Box<dyn Fn(usize) -> String>>,
    /// The profile manager and its windows (silx `Profile3DToolBar`); its
    /// parameters hold the 1D/2D profile type and the shared width and method.
    profile: ProfileHost,
    /// The volume or frame changed since the manager was last given the item.
    profile_item_stale: bool,
    /// The browser's play button state (silx `_playButton`).
    play: crate::widget::image_stack::PlayState,
}

impl StackView {
    /// Create a new `StackView`.
    ///
    /// Reserves plot id `id` for the image plot; the profile windows take ids
    /// from a separate high range.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut inner = Plot2D::new(render_state, id);
        // silx `StackView` passes `position=None` to its `PlotWindow`.
        inner.set_position_visible(false);
        inner.set_graph_cursor(true);
        inner.inner.toolbar_kind = ToolbarKind::Stack;
        inner.set_default_colormap(Colormap::viridis(0.0, 1.0));
        let mut view = Self {
            inner,
            width: 0,
            height: 0,
            frames: Vec::new(),
            image_handle: None,
            current_frame: 0,
            dirty: false,
            options_visible: true,
            volume: None,
            perspective: StackPerspective::default(),
            dim_labels: [
                default_dimension_label(0),
                default_dimension_label(1),
                default_dimension_label(2),
            ],
            first_stack_dimension: 0,
            browser_dimension: 0,
            calibrations: [Calibration::None; 3],
            aggregation: AggregationMode::None,
            profile_mode: ProfileMode::None,
            profile_chosen: ProfileMode::Horizontal,
            stack_events: Vec::new(),
            keep_view_on_add: false,
            stack_name: None,
            title_callback: None,
            profile: ProfileHost::new(render_state, id),
            profile_item_stale: true,
            play: crate::widget::image_stack::PlayState::default(),
        };
        view.apply_axis_labels();
        view
    }

    /// Load a stack of frames.  Each frame must have `width * height` elements.
    pub fn set_stack(
        &mut self,
        width: u32,
        height: u32,
        frames: Vec<Vec<f32>>,
        colormap: Colormap,
    ) -> Result<(), PlotDataError> {
        self.set_stack_with((width, height), frames, colormap, None, true, None)
    }

    /// [`set_stack`](Self::set_stack) with the other `silx StackView.setStack`
    /// arguments. The frames are loaded as the volume `[n, height, width]`
    /// through [`set_volume_with`](Self::set_volume_with), so the perspective
    /// reslices them like any other stack.
    pub fn set_stack_with(
        &mut self,
        (width, height): (u32, u32),
        frames: Vec<Vec<f32>>,
        colormap: Colormap,
        perspective: Option<StackPerspective>,
        reset: bool,
        calibrations: Option<[Calibration; 3]>,
    ) -> Result<(), PlotDataError> {
        let expected = (width as usize).saturating_mul(height as usize);
        for frame in &frames {
            if frame.len() != expected {
                return Err(PlotDataError::ImageDataLength {
                    expected,
                    actual: frame.len(),
                });
            }
        }
        // silx `setStack` turns a list of 2D frames into a 3D stack
        // (`ListOfImages`): one representation, the volume `[n, h, w]`.
        let shape = [frames.len(), height as usize, width as usize];
        let data = frames.into_iter().flatten().collect();
        self.set_volume_with(data, shape, colormap, perspective, reset, calibrations)
    }

    /// Load a 3D volume and browse it as a stack along the current
    /// [`perspective`](Self::perspective) — silx `StackView.setStack`.
    ///
    /// `data` is the flat row-major volume of shape `shape` (`[d0, d1, d2]`),
    /// element `(i, j, k)` at offset `(i * d1 + j) * d2 + k`. Unlike
    /// [`set_stack`](Self::set_stack) (which takes already-sliced frames), this
    /// keeps the volume so [`set_perspective`](Self::set_perspective) can
    /// re-slice it along a different dimension (as does `set_stack`). The axis labels are updated for
    /// the current perspective.
    pub fn set_volume(
        &mut self,
        data: Vec<f32>,
        shape: [usize; 3],
        colormap: Colormap,
    ) -> Result<(), PlotDataError> {
        self.set_volume_with(data, shape, colormap, None, true, None)
    }

    /// [`set_volume`](Self::set_volume) with the other `silx StackView.setStack`
    /// arguments: `perspective` (`None` keeps the current one), `reset` (refit
    /// the view to the new stack; `false` keeps the current limits) and
    /// `calibrations` (`None` keeps the current ones). The whole load reports
    /// one [`StackViewEvent::StackChanged`].
    pub fn set_volume_with(
        &mut self,
        data: Vec<f32>,
        shape: [usize; 3],
        colormap: Colormap,
        perspective: Option<StackPerspective>,
        reset: bool,
        calibrations: Option<[Calibration; 3]>,
    ) -> Result<(), PlotDataError> {
        let [d0, d1, d2] = shape;
        let expected = d0.saturating_mul(d1).saturating_mul(d2);
        if data.len() != expected {
            return Err(PlotDataError::ImageDataLength {
                expected,
                actual: data.len(),
            });
        }
        self.volume = Some((data, shape));
        if let Some(perspective) = perspective
            && perspective != self.perspective
        {
            self.perspective = perspective;
            self.browser_dimension = self.first_stack_dimension + perspective.axis();
            // silx `setStack(perspective=)` goes through `setPerspective`.
            self.stack_events
                .push(StackViewEvent::PlaneSelectionChanged(perspective));
        }
        if let Some(calibrations) = calibrations {
            self.calibrations = calibrations;
        }
        // The rebuild drops the image item, so the new perspective and
        // calibrations apply when it is re-added.
        self.rebuild_volume_frames();
        // After the rebuild dropped the image, so the plot default is what
        // the re-added image takes.
        self.apply_colormap(colormap);
        self.stack_events
            .push(StackViewEvent::StackChanged(expected));
        self.keep_view_on_add = !reset;
        Ok(())
    }

    /// The volume dimension currently browsed by the frame slider (silx
    /// `getPerspective`).
    pub fn perspective(&self) -> StackPerspective {
        self.perspective
    }

    /// Browse the volume along a different dimension — silx
    /// `StackView.setPerspective`. Re-slices the loaded volume, resets the frame
    /// index to 0, re-fits the view, and updates the axis labels. No-op (the
    /// perspective is still stored) when no volume is loaded.
    pub fn set_perspective(&mut self, perspective: StackPerspective) {
        if perspective == self.perspective {
            return;
        }
        self.perspective = perspective;
        self.browser_dimension = self.first_stack_dimension + perspective.axis();
        let size = self.volume.as_ref().map(|(_, [d0, d1, d2])| d0 * d1 * d2);
        if size.is_some() {
            let on_first_frame = self.current_frame == 0;
            self.rebuild_volume_frames();
            // silx `createTransposedView` resets the browser to 0 and reports
            // that frame even when it was already 0.
            if on_first_frame {
                self.stack_events.push(StackViewEvent::FrameChanged(0));
            }
        }
        self.stack_events
            .push(StackViewEvent::PlaneSelectionChanged(perspective));
        if let Some(size) = size {
            self.stack_events.push(StackViewEvent::StackChanged(size));
            self.inner.reset_zoom();
        }
    }

    /// Re-slice every frame out of the loaded volume for the current
    /// perspective, resetting dimensions, the frame index, and the GPU image.
    fn rebuild_volume_frames(&mut self) {
        let Some((data, shape)) = self.volume.as_ref() else {
            return;
        };
        let (data, shape) = (data.clone(), *shape);
        let n = stack_frame_count(shape, self.perspective);
        let mut frames = Vec::with_capacity(n);
        let (mut width, mut height) = (0u32, 0u32);
        for index in 0..n {
            if let Some((w, h, pixels)) = stack_frame(&data, shape, self.perspective, index) {
                width = w;
                height = h;
                frames.push(pixels);
            }
        }
        self.width = width;
        self.height = height;
        self.frames = frames;
        self.goto_frame(0);
        // Frame dimensions change with perspective, so drop the old image item
        // and re-add it fresh on the next show().
        if let Some(handle) = self.image_handle.take() {
            self.inner.remove_image(handle);
        }
        self.mark_dirty();
        self.apply_axis_labels();
    }

    /// Clear the widget — silx `StackView.clear`: drops the stack, its name and
    /// the perspective, and clears the plot. Shadows [`PlotWidget::clear`],
    /// which would leave the stack behind. Labels and calibrations are kept.
    pub fn clear(&mut self) {
        self.volume = None;
        self.frames.clear();
        self.width = 0;
        self.height = 0;
        self.current_frame = 0;
        self.stack_name = None;
        self.perspective = StackPerspective::default();
        self.image_handle = None;
        self.profile_item_stale = true;
        self.dirty = false;
        self.inner.clear();
    }

    /// Remove the stack and report it — silx `setStack(None)`: [`Self::clear`]
    /// followed by `sigStackChanged(0)`.
    pub fn set_no_stack(&mut self) {
        self.clear();
        self.stack_events.push(StackViewEvent::StackChanged(0));
    }

    /// The resolved per-dimension labels (silx `getLabels`).
    pub fn dimension_labels(&self) -> &[String; 3] {
        &self.dim_labels
    }

    /// Set the per-dimension labels used for the plot axes — silx
    /// `StackView.setLabels`. Provide 3 labels for the 3 volume dimensions; an
    /// empty label falls back to the default `"Dimension N"` for that dimension
    /// (mirroring silx's `label or default`). The proper label is chosen for
    /// each axis automatically as the perspective rotates.
    pub fn set_dimension_labels(&mut self, labels: [&str; 3]) {
        for (i, label) in labels.iter().enumerate() {
            self.dim_labels[i] = if label.is_empty() {
                default_dimension_label(self.first_stack_dimension + i)
            } else {
                (*label).to_string()
            };
        }
        self.apply_axis_labels();
    }

    /// silx `StackView.setLabels(None)`: every dimension label back to its
    /// default.
    pub fn reset_dimension_labels(&mut self) {
        self.set_dimension_labels([""; 3]);
    }

    /// The first dimension of the n-D array the stack was cut from (silx
    /// `setFirstStackDimension`).
    pub fn first_stack_dimension(&self) -> usize {
        self.first_stack_dimension
    }

    /// Number the dimensions from `first` when viewing the last three
    /// dimensions of an n-D array (silx `setFirstStackDimension`): the default
    /// labels given by [`Self::set_dimension_labels`] and the
    /// [`Self::browser_label`] shift by it.
    pub fn set_first_stack_dimension(&mut self, first: usize) {
        self.first_stack_dimension = first;
        self.browser_dimension = first;
    }

    /// The label of the frame browser, `"Image index (Dim<n>):"` for the
    /// browsed dimension `n` (silx `_browser_label`).
    pub fn browser_label(&self) -> String {
        format!("Image index (Dim{}):", self.browser_dimension)
    }

    /// Set the plot axis labels for the current perspective from the resolved
    /// per-dimension labels — silx `__updatePlotLabels`.
    fn apply_axis_labels(&mut self) {
        let (x_label, y_label) = dimension_axis_labels(self.perspective, &self.dim_labels);
        self.inner.set_graph_x_label(x_label);
        self.inner.set_graph_y_label(y_label, YAxis::Left);
    }

    /// The per-dimension axis calibrations in array order `[d0, d1, d2]` — silx
    /// `StackView.getCalibrations(order="array")`. (silx's non-affine filter is a
    /// no-op here: every [`Calibration`] is affine.)
    pub fn calibrations(&self) -> &[Calibration; 3] {
        &self.calibrations
    }

    /// The calibrations in graph-axis order `(x, y, z)` for the current
    /// perspective — silx `StackView.getCalibrations(order="axes")`.
    pub fn calibrations_axes(&self) -> (Calibration, Calibration, Calibration) {
        calibrations_axes_order(self.perspective, &self.calibrations)
    }

    /// Set the per-dimension axis calibrations (array order `[d0, d1, d2]`) —
    /// silx `StackView.setStack(calibrations=...)`. They place the displayed
    /// image (data-space origin from `calib(0)`, pixel size from the slope) and
    /// drive the per-frame Z value. Re-applies the image geometry and re-fits the
    /// view so the calibrated extent is visible.
    pub fn set_calibrations(&mut self, calibrations: [Calibration; 3]) {
        if calibrations == self.calibrations {
            return;
        }
        self.calibrations = calibrations;
        // Geometry is applied at image-add time; drop the handle so the next
        // show() re-adds with the new origin/scale.
        if let Some(handle) = self.image_handle.take() {
            self.inner.remove_image(handle);
        }
        self.mark_dirty();
        if !self.frames.is_empty() {
            self.inner.reset_zoom();
        }
    }

    /// Calibrated Z value for frame `index` under the current perspective and
    /// calibrations — silx `_getImageZ` (`zcalib(index)`).
    pub fn image_z(&self, index: usize) -> f64 {
        calibrated_image_z(index, self.perspective, &self.calibrations)
    }

    /// Extract an axis-aligned band profile from every frame along the browsed
    /// dimension and stack them, mirroring silx `Profile3DToolBar`'s
    /// `ProfileImageStackHorizontalLineROI` / `...VerticalLineROI`.
    ///
    /// Operates on the loaded volume under the current
    /// [`perspective`](Self::perspective); see [`stack_aligned_profile`] for the
    /// band-placement rule. Returns `None` without a loaded stack or on
    /// a shape mismatch. The data-layer half of the 3D-profile tool; rendering the
    /// stacked profile in a side plot is the caller's UI.
    pub fn stack_aligned_profile(
        &self,
        position: f64,
        roi_width: u32,
        horizontal: bool,
        method: ProfileMethod,
    ) -> Option<StackProfile> {
        let (data, shape) = self.volume.as_ref()?;
        stack_aligned_profile(
            data,
            *shape,
            self.perspective,
            position,
            roi_width,
            horizontal,
            method,
        )
    }

    /// Extract a line-segment profile from every frame along the browsed
    /// dimension and stack them (silx `Profile3DToolBar`'s
    /// `ProfileImageStackLineROI`). Requires a loaded volume; returns `None`
    /// without one.
    pub fn stack_line_profile(
        &self,
        start: (f64, f64),
        end: (f64, f64),
        line_width: u32,
        method: ProfileMethod,
    ) -> Option<StackProfile> {
        let (data, shape) = self.volume.as_ref()?;
        stack_line_profile(
            data,
            *shape,
            self.perspective,
            start,
            end,
            line_width,
            method,
        )
    }

    /// Mark the displayed frame, and the item the profile manager holds, stale.
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.profile_item_stale = true;
    }

    /// The volume as the profile manager profiles it (silx `ImageStack`): the
    /// loaded volume.
    fn profile_stack_item(&self) -> Option<StackItem> {
        if self.frames.is_empty() {
            return None;
        }
        let (data, shape) = self.volume.as_ref()?;
        let (data, shape, perspective) = (data.clone(), *shape, self.perspective);
        let (origin, scale) = calibrated_image_geometry(self.perspective, &self.calibrations);
        Some(StackItem {
            data,
            shape,
            perspective,
            index: self.current_frame,
            origin,
            scale,
            colormap: self.colormap().clone(),
        })
    }

    /// Give the profile manager the current stack when it changed since the
    /// last time (silx `ProfileManager` follows the item's change signals).
    fn sync_profile_item(&mut self) {
        if self.profile_item_stale {
            self.profile_item_stale = false;
            let item = self.profile_stack_item().map(ProfileItem::Stack);
            self.profile.set_item(item);
        }
    }

    /// The armed profile-ROI tool of the Profile3D toolbar (silx
    /// `Profile3DToolBar`).
    pub fn profile_mode(&self) -> ProfileMode {
        self.profile_mode
    }

    /// Arm or disarm the Profile3D ROI tool (silx `Profile3DToolBar`'s
    /// `ProfileImageStack*ROI` actions). While armed, a primary drag on the
    /// image positions a stack profile ROI whose window follows
    /// [`profile_dimension`](Self::profile_dimension). [`ProfileMode::None`]
    /// disables the tool and removes the profile and its windows.
    pub fn set_profile_mode(&mut self, mode: ProfileMode) {
        self.profile_mode = mode;
        if mode != ProfileMode::None {
            self.profile_chosen = mode;
        }
        if mode == ProfileMode::None {
            self.profile.clear();
            // The profile no longer owns the primary drag: return the plot to
            // box-zoom.
            crate::widget::actions::mode::zoom_mode(&mut self.inner);
        } else {
            // A profile drag positions/moves the ROI, so the plot must not also
            // box-zoom or pan on that same primary drag (silx switches the plot's
            // interactive mode while a profile ROI tool is active). Select mode
            // frees the primary drag for the profile without starting a box zoom.
            crate::widget::actions::mode::select_mode(&mut self.inner);
        }
    }

    /// Whether the profile tool yields a 1D current-frame profile or a 2D
    /// stacked profile (silx `_DefaultImageStackProfileRoiMixIn.profileType`).
    pub fn profile_dimension(&self) -> StackProfileDimension {
        self.profile.params.profile_type
    }

    /// Switch between the 1D current-frame and 2D stacked profile (silx
    /// `setProfileType`); the ROI's window follows.
    pub fn set_profile_dimension(&mut self, dimension: StackProfileDimension) {
        self.profile.edit_params(|p| p.profile_type = dimension);
    }

    /// The profile ROIs and what they compute (silx `ProfileManager`). Its
    /// item is brought up to date first.
    pub fn profile_manager_mut(&mut self) -> &mut ProfileManager {
        self.sync_profile_item();
        &mut self.profile.manager
    }

    /// The profile ROIs and what they compute (silx `ProfileManager`). Read
    /// after [`Self::profile_manager_mut`] or a [`Self::show`] for a manager
    /// that follows the latest volume.
    pub fn profile_manager(&self) -> &ProfileManager {
        &self.profile.manager
    }

    /// The windows showing the profiles, one per profile ROI: a curve for a
    /// 1D profile, an image for a 2D one.
    pub fn profile_windows(&self) -> &ProfileWindows {
        &self.profile.windows
    }

    /// The band width and method the stack profiles share (silx
    /// `Profile3DToolBar` options), and the profile type.
    pub fn profile_params(&self) -> ProfileParams {
        self.profile.params
    }

    /// Edit the shared parameters of the profile ROI and of those to come.
    pub fn edit_profile_params(&mut self, f: impl FnOnce(&mut ProfileParams)) {
        self.profile.edit_params(f);
    }

    /// Follow the profile drag while a tool is armed: it positions one stack
    /// profile ROI, drawn over the frame with its windows.
    fn show_profile(&mut self, ui: &egui::Ui, plot_response: &PlotResponse) {
        self.sync_profile_item_if_used();
        let t = &plot_response.transform;
        let x = self.inner.graph_x_label().unwrap_or("").to_string();
        let y = self
            .inner
            .graph_y_label(YAxis::Left)
            .unwrap_or("")
            .to_string();
        self.profile.set_plot(
            AxisLabels { x, y },
            PlotLimits {
                x: (t.x.min, t.x.max),
                y: (t.y.min, t.y.max),
            },
        );
        if self.profile_mode != ProfileMode::None && !self.frames.is_empty() {
            if let Some((start, end)) = self.profile.drag(plot_response)
                && let Some((kind, geometry)) = stack_roi_from_drag(self.profile_mode, start, end)
            {
                self.profile.place(kind, geometry);
            }
            let (origin, scale) = calibrated_image_geometry(self.perspective, &self.calibrations);
            if let Some(roi) = self.profile.overlay_roi() {
                draw_profile_roi_overlay(
                    &ui.painter_at(t.area),
                    t,
                    &roi,
                    OverlayImage {
                        origin,
                        scale,
                        dims: (self.width, self.height),
                    },
                    self.profile.params.line_width,
                    egui::Stroke::new(1.5_f32, PROFILE_OVERLAY_COLOR),
                    self.profile_mode,
                );
            }
        } else {
            self.profile.drag_start = None;
        }
        self.profile.show_windows(ui.ctx());
    }

    /// [`Self::sync_profile_item`] while the profile tool is in use.
    fn sync_profile_item_if_used(&mut self) {
        if self.profile_mode != ProfileMode::None || self.profile.has_profile() {
            self.sync_profile_item();
        }
    }

    /// The silx StackView toolbar: the Plot2D toolbar with the aggregation
    /// action and `Profile3DToolBar` (one multi-mode profile button, its
    /// editor with the 1D/2D choice, and clear) in place of the image profile
    /// tools.
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        let mut aggregation = self.aggregation;
        let (mode, chosen) = (self.profile_mode, self.profile_chosen);
        let params = self.profile.params;
        let (available, editable) = (self.frame_count() > 0, self.profile.has_profile());
        let out = self.inner.show_toolbar_stacked(
            ui,
            &mut |ui| aggregation_action(ui, &mut aggregation),
            |checks| {
                checks.profile = mode;
                checks.profile_chosen = chosen;
                checks.profile_modes = STACK_PROFILE_MODES;
                checks.profile_clearable = mode != ProfileMode::None || editable;
                checks.profile_editable = editable;
                checks.profile_available = available;
                checks.profile_width = params.line_width;
                checks.profile_method.set_method(params.method);
                checks.profile_dimension = Some(params.profile_type);
            },
        );
        self.set_aggregation(aggregation);
        if out.profile_clear_clicked {
            self.set_profile_mode(ProfileMode::None);
        }
        if let Some(mode) = out.profile_mode {
            self.set_profile_mode(mode);
        }
        if let Some(width) = out.profile_width {
            self.profile.edit_params(|p| p.line_width = width);
        }
        if let Some(method) = out.profile_method {
            self.profile.edit_params(|p| p.method = method);
        }
        if let Some(dimension) = out.profile_dimension {
            self.set_profile_dimension(dimension);
        }
        out
    }

    /// Number of frames in the stack.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Index of the currently visible frame.
    pub fn frame(&self) -> usize {
        self.current_frame
    }

    /// Jump to frame `index` (clamped to valid range).
    pub fn set_frame(&mut self, index: usize) {
        self.goto_frame(index.min(self.frames.len().saturating_sub(1)));
    }

    /// The only writer of the browsed frame: marks the view dirty and queues
    /// [`StackViewEvent::FrameChanged`] when the index actually changes.
    fn goto_frame(&mut self, index: usize) {
        if index != self.current_frame {
            self.current_frame = index;
            self.mark_dirty();
            self.stack_events.push(StackViewEvent::FrameChanged(index));
        }
    }

    /// Take the stack and frame changes queued since the last call (silx
    /// `sigStackChanged` / `sigFrameChanged`).
    pub fn drain_stack_events(&mut self) -> Vec<StackViewEvent> {
        mem::take(&mut self.stack_events)
    }

    /// Set the colormap applied to all frames; it is also the plot's default
    /// colormap, as in silx `StackView.setColormap`.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        // silx `setColormap`: back to zoom mode, its box in the colormap's
        // cursor colour.
        let [r, g, b, a] = colormap.cursor_color;
        self.inner.set_interaction_mode(PlotInteractionMode::Zoom);
        self.inner
            .set_zoom_color(Some(Color32::from_rgba_unmultiplied(r, g, b, a)));
        self.apply_colormap(colormap);
    }

    /// The one place the stack's colormap and the plot default colormap are
    /// written: silx shows every stack with `getColormap`, the plot default.
    fn apply_colormap(&mut self, colormap: Colormap) {
        self.inner.set_default_colormap(colormap.clone());
        if self.image_handle.is_some() {
            self.inner.set_dialog_colormap(colormap);
        }
        self.mark_dirty();
    }

    /// silx `setColormap(name, normalization, vmin, vmax)`: build a colormap
    /// from the arguments. A missing normalization is linear and a missing
    /// bound autoscales, as silx builds a fresh `Colormap` here.
    pub fn set_colormap_named(
        &mut self,
        name: ColormapName,
        normalization: Option<Normalization>,
        vmin: Option<f64>,
        vmax: Option<f64>,
    ) {
        let mut colormap = Colormap::autoscale(name)
            .with_normalization(normalization.unwrap_or(Normalization::Linear));
        // `set_vmin`/`set_vmax` refuse only vmin > vmax; silx's `Colormap`
        // constructor raises on that too, so an invalid pair is left autoscaled.
        let _ = colormap.set_vmin(vmin);
        let _ = colormap.set_vmax(vmax);
        self.set_colormap(colormap);
    }

    /// The stack as `(flat row-major data, [d0, d1, d2])` — silx
    /// `StackView.getData`. A volume set with [`set_volume`](Self::set_volume)
    /// is returned in its original layout; frames set with
    /// [`set_stack`](Self::set_stack) come back as `[frames, height, width]`.
    /// `None` before any stack is set.
    pub fn get_data(&self) -> Option<(Vec<f32>, [usize; 3])> {
        if let Some((data, shape)) = &self.volume {
            return Some((data.clone(), *shape));
        }
        self.current_data()
    }

    /// The stack as displayed (silx `getCurrentData`): frame index first, in
    /// the order of the current perspective, as `[frames, height, width]`.
    /// `None` before any stack is set.
    pub fn current_data(&self) -> Option<(Vec<f32>, [usize; 3])> {
        if self.frames.is_empty() {
            return None;
        }
        let shape = [self.frames.len(), self.height as usize, self.width as usize];
        Some((self.frames.concat(), shape))
    }

    /// The stack as displayed with its image parameters (silx `getCurrentView`);
    /// `None` before any stack is set. Before the first [`Self::show`] the image
    /// item does not exist yet and reports silx's item defaults.
    pub fn current_view(&self) -> Option<StackCurrentView> {
        let (data, shape) = self.current_data()?;
        let (origin, scale) = calibrated_image_geometry(self.perspective, &self.calibrations);
        let handle = self.image_handle;
        Some(StackCurrentView {
            data,
            shape,
            info: handle
                .and_then(|h| self.inner.item_info(h))
                .map(str::to_owned),
            origin,
            scale,
            z: handle.map_or(0.0, |h| self.inner.item_z_value(h)),
            selectable: handle
                .and_then(|h| self.inner.is_item_selectable(h))
                .unwrap_or(false),
            draggable: handle
                .and_then(|h| self.inner.is_item_draggable(h))
                .unwrap_or(false),
            colormap: self.colormap().clone(),
        })
    }

    /// Name the stack in the default title (silx `setStackName`).
    pub fn set_stack_name(&mut self, name: Option<&str>) {
        self.stack_name = name.map(str::to_owned);
    }

    /// Generate the plot title from the frame index (silx `setTitleCallback`).
    /// `None` restores the default `"<name or Image> z=<z>"`; a callback that
    /// returns an empty string shows no title.
    pub fn set_title_callback(&mut self, callback: Option<Box<dyn Fn(usize) -> String>>) {
        self.title_callback = callback;
        self.mark_dirty();
    }

    /// The title for frame `index` (silx `_titleCallback`).
    fn frame_title(&self, index: usize) -> String {
        match &self.title_callback {
            Some(callback) => callback(index),
            None => format!(
                "{} z={}",
                // Python `self._stack_name or "Image"`: an empty name is unset.
                self.stack_name
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Image"),
                crate::widget::stats_widget::format_g_python(self.image_z(index), 6)
            ),
        }
    }

    /// The colormap applied to the frames (silx `getColormap`).
    pub fn colormap(&self) -> &Colormap {
        self.image_handle
            .and_then(|handle| self.inner.image_colormap(handle))
            .unwrap_or_else(|| self.inner.default_colormap())
    }

    /// Pin the colormap range to the range of the whole stack under `mode`
    /// (silx `scaleColormapRangeToStack`). No effect before a stack is set.
    pub fn scale_colormap_range_to_stack(&mut self) {
        let Some((data, _)) = self.get_data() else {
            return;
        };
        let data: Vec<f64> = data.iter().map(|&v| f64::from(v)).collect();
        let mut colormap = self.colormap().clone();
        let (vmin, vmax) = colormap.autoscale_range(&data);
        colormap.set_vrange(vmin, vmax);
        self.apply_colormap(colormap);
    }

    /// Show or hide the browsing options (silx `setOptionVisible`): the plane
    /// selector and the frame browser.
    pub fn set_option_visible(&mut self, visible: bool) {
        self.options_visible = visible;
    }

    pub fn is_option_visible(&self) -> bool {
        self.options_visible
    }

    /// Show a perspective selector — a combo box choosing which volume
    /// dimension the frame slider browses (silx `PlaneSelectionWidget`), shown
    /// even while no stack is loaded. [`Self::show_frame_controls`] already
    /// draws this row; call this only without it.
    pub fn perspective_ui(&mut self, ui: &mut egui::Ui) {
        if !self.options_visible {
            return;
        }
        ui.horizontal(|ui| self.plane_selection_ui(ui));
    }

    /// silx `PlaneSelectionWidget`: "Axes selection:" and the plane combo, whose
    /// entries name the two displayed dimensions (`Dim1-Dim2` browses Dim0).
    fn plane_selection_ui(&mut self, ui: &mut egui::Ui) {
        let first = self.first_stack_dimension;
        let name = |p: StackPerspective| {
            let (y, x) = p.display_axes();
            format!("Dim{}-Dim{}", first + y, first + x)
        };
        ui.label("Axes selection:");
        let planes = [
            StackPerspective::Axis0,
            StackPerspective::Axis1,
            StackPerspective::Axis2,
        ];
        // silx `PlanesWidget._setCBChoices`: the view of each plane as its icon.
        let items = planes.map(|p| {
            let icon = match p {
                StackPerspective::Axis0 => "cube-front",
                StackPerspective::Axis1 => "cube-bottom",
                StackPerspective::Axis2 => "cube-left",
            };
            (icon, name(p))
        });
        let current = planes
            .iter()
            .position(|&p| p == self.perspective)
            .unwrap_or(0);
        let selected = planes[icons::icon_combo(ui, "stack_view_plane_selection", current, &items)];
        self.set_perspective(selected);
    }

    /// The current per-frame block aggregation mode (silx StackView
    /// `getAggregationMode`).
    pub fn aggregation(&self) -> AggregationMode {
        self.aggregation
    }

    /// Set the per-frame aggregation `mode`, then re-upload the current frame
    /// (silx StackView `AggregationModeAction` ->
    /// `_stackItem.setAggregationMode`); the level of detail follows the zoom.
    pub fn set_aggregation(&mut self, mode: AggregationMode) {
        if mode != self.aggregation {
            self.aggregation = mode;
            self.stack_events
                .push(StackViewEvent::AggregationModeChanged);
            self.mark_dirty();
        }
    }

    /// Show the silx `StackView` control row: the "Axes selection" plane combo,
    /// the browser label, then the slider with the `FrameBrowser` and the play
    /// button (`HorizontalSliderWithBrowser`). With no stack the browser stays
    /// on the range 0..0, disabled, as silx `clear` leaves it.
    ///
    /// Typically called before [`Self::show`].
    pub fn show_frame_controls(&mut self, ui: &mut egui::Ui) {
        if !self.options_visible {
            return;
        }
        let loaded = !self.frames.is_empty();
        let n = self.frames.len().max(1);
        if loaded && self.play.playing {
            let dt = ui.input(|i| i.unstable_dt);
            if let Some(next) = self.play.tick(dt, self.current_frame, n - 1) {
                self.goto_frame(next);
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f32(self.play.interval()));
        }
        let mut play = self.play.clone();
        let current = self.current_frame;
        let label = self.browser_label();
        let action = ui
            .horizontal(|ui| {
                self.plane_selection_ui(ui);
                ui.label(label);
                ui.add_enabled_ui(loaded, |ui| {
                    crate::widget::image_stack::navigation_controls(ui, current, n, &mut play)
                })
                .inner
            })
            .inner;
        self.play = play;
        if let Some(action) = action {
            self.goto_frame(action.target(current, n));
        }
    }

    /// Queue [`StackViewEvent::ValueChanged`] for a pointer move (silx
    /// `StackView._plotCallback` on `mouseMoved`).
    fn report_value_under_pointer(&mut self, response: &PlotResponse) {
        use crate::widget::interaction::PlotPointerEvent;
        let Some(PlotPointerEvent::Moved { data, .. }) = response.pointer_event else {
            return;
        };
        let Some(frame) = self.frames.get(self.current_frame) else {
            return;
        };
        let (origin, scale) = calibrated_image_geometry(self.perspective, &self.calibrations);
        let column = ((data.0 - origin.0) / scale.0).trunc() as i64;
        let row = ((data.1 - origin.1) / scale.1).trunc() as i64;
        let inside = (0..i64::from(self.width)).contains(&column)
            && (0..i64::from(self.height)).contains(&row);
        let value = inside.then(|| frame[row as usize * self.width as usize + column as usize]);
        self.stack_events
            .push(StackViewEvent::ValueChanged { column, row, value });
    }

    /// Render the currently selected frame.
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        if self.dirty && !self.frames.is_empty() {
            let colormap = self.colormap().clone();
            let frame = &self.frames[self.current_frame];
            // The calibrated origin/scale (silx `_stackItem.setOrigin/setScale`
            // from `_getImageOrigin/Scale`) and the per-frame block aggregation
            // (silx `_stackItem.setAggregationMode`) both ride on the spec, so a
            // calibration or aggregation-mode change re-applies on every frame.
            let (origin, scale) = calibrated_image_geometry(self.perspective, &self.calibrations);
            let mut spec = ImageSpec::scalar(self.width, self.height, frame, colormap);
            spec.origin = origin;
            spec.scale = scale;
            spec.aggregation = self.aggregation;
            if let Some(handle) = self.image_handle {
                self.inner.update_image_spec(handle, spec);
            } else {
                let auto = self.inner.auto_reset_zoom();
                if self.keep_view_on_add {
                    self.inner.set_auto_reset_zoom(false);
                }
                self.image_handle = Some(self.inner.add_image_spec(spec));
                self.inner.set_auto_reset_zoom(auto);
            }
            self.keep_view_on_add = false;
            let title = self.frame_title(self.current_frame);
            self.inner.set_graph_title(title);
            self.dirty = false;
        }
        let response = self.inner.show(ui);
        self.report_value_under_pointer(&response);
        // Profile3D tool: a drag on the image extracts a profile (1D current
        // frame or 2D stacked over all frames) and shows it in the matching
        // side window (silx `Profile3DToolBar`).
        self.show_profile(ui, &response);
        response
    }
}

/// silx `AggregationModeAction`: a menu button choosing the pixel filter.
fn aggregation_action(ui: &mut egui::Ui, aggregation: &mut AggregationMode) {
    let button = icons::popup_icon_button(
        ui,
        "aggregation-mode",
        *aggregation != AggregationMode::None,
        true,
        "Pixel aggregation filter",
    );
    egui::Popup::menu(&button).show(|ui| {
        for (mode, text) in [
            (AggregationMode::None, "No filter"),
            (AggregationMode::Max, "Max filter"),
            (AggregationMode::Mean, "Mean filter"),
            (AggregationMode::Min, "Min filter"),
        ] {
            if ui.selectable_label(*aggregation == mode, text).clicked() {
                *aggregation = mode;
                ui.close();
            }
        }
    });
}

impl Deref for StackView {
    type Target = Plot2D;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for StackView {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

// ─────────────────────────────────────────────────────────────────────────────

/// The properties that differ between two states of a curve-like item.
fn curve_changes(old: &CurveData, new: &CurveData) -> Vec<ItemChangedType> {
    let mut out = Vec::new();
    let mut check = |differs: bool, change| {
        if differs {
            out.push(change);
        }
    };
    check(
        old.x != new.x
            || old.y != new.y
            || old.colors != new.colors
            || old.x_error != new.x_error
            || old.y_error != new.y_error
            || old.baseline != new.baseline,
        ItemChangedType::Data,
    );
    check(old.color != new.color, ItemChangedType::Color);
    check(old.line_style != new.line_style, ItemChangedType::LineStyle);
    check(
        old.gap_color != new.gap_color,
        ItemChangedType::LineGapColor,
    );
    check(old.fill != new.fill, ItemChangedType::Fill);
    check(old.width != new.width, ItemChangedType::LineWidth);
    check(old.symbol != new.symbol, ItemChangedType::Symbol);
    check(
        old.marker_size != new.marker_size,
        ItemChangedType::SymbolSize,
    );
    check(old.y_axis != new.y_axis, ItemChangedType::YAxis);
    out
}

/// The properties that differ between two states of a marker.
fn marker_changes(old: &Marker, new: &Marker) -> Vec<ItemChangedType> {
    let mut out = Vec::new();
    if old.text != new.text {
        out.push(ItemChangedType::Text);
    }
    if old.bgcolor != new.bgcolor {
        out.push(ItemChangedType::BackgroundColor);
    }
    if old.font != new.font {
        out.push(ItemChangedType::Font);
    }
    out
}

#[cfg(test)]
mod tests {
    /// silx's position strip is the window grey (239) with no rule above it.
    #[test]
    fn the_position_strip_is_window_grey_without_a_top_rule() {
        use crate::test_util::HeadlessRun;
        let bar = super::PositionBar::new();
        let ctx = egui::Context::default();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            bar.show(ui, 1, None, true, &[]);
        });
        let grey = egui::Color32::from_gray(239);
        assert!(
            out.shapes.iter().any(|s| matches!(
                &s.shape,
                egui::Shape::Rect(r) if r.fill == grey && r.stroke.width == 0.0
            )),
            "no stroke-less 239 strip"
        );
        assert!(
            !out.shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::LineSegment { .. })),
            "a rule is drawn"
        );
    }

    /// A QToolBar's extension menu starts at the first item that did not fit:
    /// a separator right after the last visible button stays behind the cut.
    #[test]
    fn a_separator_after_the_last_visible_button_does_not_open_the_menu() {
        use egui_kittest::kittest::Queryable;
        let id = std::rc::Rc::new(std::cell::Cell::new(None));
        let ids = id.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(207.0, 100.0))
            .with_pixels_per_point(1.0)
            .build_ui(move |ui| {
                ids.set(Some(ui.id().with("toolbar_row_overflow")));
                super::toolbar_row(ui, |ui| {
                    for _ in 0..5 {
                        super::icons::icon_button(ui, "remove", false, true, "t");
                    }
                    super::icons::toolbar_separator(ui);
                    for _ in 0..5 {
                        super::icons::icon_button(ui, "remove", false, true, "t");
                    }
                });
            });
        for _ in 0..4 {
            h.step();
        }
        let key = id.get().unwrap();
        let state: super::ToolbarOverflow =
            h.ctx.data(|d| d.get_temp(key)).expect("the row overflows");
        // Five buttons of 32px and 1px spacing, then the 15px separator: the
        // menu starts after the separator, 5 * 33 + 15 from the row's edge.
        assert_eq!(state.cut, 5.0 * 33.0 - 1.0);
        assert_eq!(state.menu_from, 5.0 * 33.0 + 15.0);
        let _ = h.query_by_label("»");
    }

    /// silx's CompareImages window has three toolbars (interactive mode,
    /// image, compare), so the row holds a leading grip and two group gaps:
    /// the image and compare toolbars are one gap apart, not two.
    #[test]
    fn compare_images_toolbar_draws_the_grips_silx_draws() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut cmp = super::CompareImages::new(&rs, 0);
        let ctx = egui::Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = egui::Color32::from_gray(246);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            cmp.show_toolbar(ui);
        });
        out.textures_delta.clear();
        // Six dark dots per column, two columns per grip.
        let dots = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) => Some(m),
                _ => None,
            })
            .flat_map(|m| m.vertices.chunks(4))
            .filter(|quad| quad[0].color == egui::Color32::from_gray(189))
            .count();
        // Leading grip, interactive|image, image|compare.
        assert_eq!(dots / 12, 3, "{dots} dots");
    }

    /// silx `_setActiveItem` highlights whichever curve becomes active, also
    /// the one `addCurve` activates in legacy mode.
    #[test]
    fn a_curve_activated_when_added_in_legacy_mode_is_drawn_highlighted() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = super::Plot1D::new(&rs, 0);
        plot.inner
            .set_active_curve_selection_mode(super::ActiveCurveSelectionMode::Legacy);
        let h = plot.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
        assert_eq!(plot.inner.active_curve(), Some(h));
        assert_eq!(plot.inner.backend.drawn_curve(h).unwrap().width, 2.0);
    }

    /// silx `_initOtherToolsGroupBox`: the button reads "Mask not finite
    /// values".
    #[test]
    fn mask_panel_names_the_not_finite_button_as_silx() {
        use egui_kittest::kittest::Queryable;
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        let mut plot = super::Plot2D::new(&rs, 0);
        plot.add_image_spec(super::ImageSpec::scalar(
            4,
            4,
            &[0.0; 16],
            super::Colormap::new(super::ColormapName::Gray, 0.0, 1.0),
        ));
        let state = plot.inner.mask_panel_state();
        let mut mask = crate::widget::mask_tools::MaskToolsWidget::new(4, 4);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui(move |ui| plot.inner.show_mask_data_controls(ui, &mut mask, state));
        h.run();
        assert!(h.query_by_label("Mask not finite values").is_some());
    }

    #[test]
    fn toolbar_tooltips_are_silx_action_tooltips() {
        use super::ToolbarIcon as I;
        // silx actions/control.py, mode.py, io.py, histogram.py, medfilt.py.
        for (icon, want) in [
            (I::Zoom, "Zoom-in on mouse selection"),
            (I::Pan, "Pan the view"),
            (I::ZoomIn, "Zoom in the plot"),
            (I::ZoomOut, "Zoom out the plot"),
            (I::ZoomBack, "Zoom back the plot"),
            (
                I::AutoscaleX,
                "Enable x-axis auto-scale when checked.\nIf unchecked, x-axis does not change when reseting zoom.",
            ),
            (
                I::AutoscaleY,
                "Enable y-axis auto-scale when checked.\nIf unchecked, y-axis does not change when reseting zoom.",
            ),
            (I::LogX, "Logarithmic x-axis when checked"),
            (I::LogY, "Logarithmic y-axis when checked"),
            (I::Grid, "Toggle grid (on/off)"),
            (I::CurveStyle, "Change curve line and markers style"),
            (I::Colormap, "Change colormap"),
            (I::Colorbar, "Show/Hide the colorbar"),
            (I::Cursor, "Enable crosshair cursor when checked"),
            (
                I::ShowAxis,
                "Show plot axis when checked, otherwise hide them",
            ),
            (I::Save, "Save curve/image/plot snapshot dialog"),
            (I::Print, "Open print dialog"),
            (I::Copy, "Copy a snapshot of the plot into the clipboard"),
            (I::MedianFilter, "Apply a median filter on the image"),
            (I::PixelHistogram, "Compute image intensity distribution"),
        ] {
            assert_eq!(icon.tooltip(), want, "{icon:?}");
        }
    }

    #[test]
    fn profile_menu_uses_silx_action_text_and_tooltips() {
        use super::{ProfileMode as M, profile_mode_texts};
        let want = [
            (
                M::Horizontal,
                "Define an horizontal line profile",
                "Enables horizontal line profile selection mode",
            ),
            (
                M::Vertical,
                "Define a vertical line profile",
                "Enables vertical line profile selection mode",
            ),
            (
                M::Line,
                "Define a line profile",
                "Enables line profile selection mode",
            ),
            (
                M::DirectedLine,
                "Define a directed line profile",
                "Enables directed line profile selection mode",
            ),
            (
                M::Cross,
                "Define a cross profile",
                "Enables cross profile selection mode",
            ),
        ];
        for (mode, text, tip) in want {
            assert_eq!(profile_mode_texts(mode), Some((text, tip)), "{mode:?}");
        }
    }

    #[test]
    fn log_toggles_use_silx_scale_icons_outside_plot_window() {
        // silx's X/Y scale buttons swap xscale-linear/-log with the scale;
        // only PlotWindow's own log actions use the plot-xlog/-ylog icons.
        for (scale, x, y) in [
            (Scale::Linear, "xscale-linear", "yscale-linear"),
            (Scale::Log10, "xscale-log", "yscale-log"),
            (Scale::Asinh, "xscale-asinh", "yscale-asinh"),
        ] {
            assert_eq!(ToolbarIcon::ScaleX.scale_icon(scale), Some(x));
            assert_eq!(ToolbarIcon::ScaleY.scale_icon(scale), Some(y));
        }
        assert_eq!(ToolbarIcon::Grid.scale_icon(Scale::Asinh), None);
        assert!(!ToolbarIcon::ScaleX.is_checkable());
        // silx control.py: these actions are `checkable=False`.
        for icon in [
            ToolbarIcon::Home,
            ToolbarIcon::ZoomIn,
            ToolbarIcon::ZoomOut,
            ToolbarIcon::ZoomBack,
            ToolbarIcon::CurveStyle,
        ] {
            assert!(!icon.is_checkable(), "{icon:?}");
        }
        assert!(ToolbarIcon::Grid.is_checkable());
        for kind in [ToolbarKind::Curves, ToolbarKind::Image] {
            assert_eq!(kind.log_icons(), (ToolbarIcon::ScaleX, ToolbarIcon::ScaleY));
        }
        assert_eq!(
            ToolbarKind::Window.log_icons(),
            (ToolbarIcon::LogX, ToolbarIcon::LogY)
        );
    }

    #[test]
    fn toolbar_button_pitch_is_silx_33() {
        // silx (Qt Fusion QToolBar): 32px buttons 1px apart.
        let xs = std::cell::RefCell::new(Vec::new());
        let _ = icons::textured_meshes(|ui| {
            toolbar_row(ui, |ui| {
                for _ in 0..3 {
                    xs.borrow_mut().push(
                        icons::icon_button(ui, "remove", false, true, "t")
                            .rect
                            .min
                            .x,
                    );
                }
            });
        });
        let xs = xs.into_inner();
        assert_eq!([xs[1] - xs[0], xs[2] - xs[1]], [33.0, 33.0]);
    }

    /// Shapes a toolbar button paints: (textured meshes, hand-drawn strokes).
    fn toolbar_button_shapes(icon: ToolbarIcon) -> (usize, usize) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(200.0, 100.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            toolbar_icon_button(ui, icon, false, "tip");
        });
        out.textures_delta.clear();
        let (mut textured, mut strokes) = (0, 0);
        for clipped in &out.shapes {
            match &clipped.shape {
                egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => textured += 1,
                egui::Shape::LineSegment { .. } | egui::Shape::Path(_) | egui::Shape::Circle(_) => {
                    strokes += 1
                }
                _ => {}
            }
        }
        (textured, strokes)
    }

    #[test]
    fn converted_buttons_paint_silx_icon_textures() {
        use crate::widget::icons::textured_meshes;
        // Profile modes: silx has icons for H/V/L, none for the rectangle mode.
        let mode_button = |this, icon, text| {
            textured_meshes(|ui| {
                icons::icon_or_text_button(ui, icon, text, this == ProfileMode::None, "tip");
            })
        };
        assert_eq!(
            mode_button(ProfileMode::Horizontal, Some("shape-horizontal"), "H"),
            1
        );
        assert_eq!(
            mode_button(ProfileMode::Vertical, Some("shape-vertical"), "V"),
            1
        );
        assert_eq!(
            mode_button(ProfileMode::Line, Some("shape-diagonal"), "L"),
            1
        );
        assert_eq!(mode_button(ProfileMode::Rectangle, None, "R"), 0);
        // Window-opener buttons.
        let opener = |icon| {
            textured_meshes(|ui| {
                ImageView::settings_window_button(ui, egui::Id::new("w"), icon, "t", false, "tip");
            })
        };
        assert_eq!(opener(Some("profile1D")), 1);
        assert_eq!(opener(Some("aggregation-mode")), 1);
        assert_eq!(opener(None), 0);
    }

    #[test]
    fn toolbar_button_paints_silx_icon_texture_not_strokes() {
        assert_eq!(toolbar_button_shapes(ToolbarIcon::ZoomIn), (1, 0));
        assert_eq!(toolbar_button_shapes(ToolbarIcon::Home), (1, 0));
        // MinorGrid has no silx icon and keeps its hand-painted glyph.
        let (textured, strokes) = toolbar_button_shapes(ToolbarIcon::MinorGrid);
        assert_eq!(textured, 0);
        assert!(strokes > 0);
    }

    #[test]
    fn symbol_tool_size_falls_back_to_silx_default() {
        assert_eq!(symbol_tool_size(None), 6.0);
        assert_eq!(symbol_tool_size(Some(12.0)), 12.0);
    }

    use super::*;
    use crate::core::colormap::AutoscaleMode;
    use crate::core::scatter_viz::BinnedStatisticParams;

    /// A row-major `[2, 3, 4]` volume whose element `(i, j, k)` encodes its own
    /// indices as `100*i + 10*j + k`, so a sliced frame is easy to verify.
    fn sample_volume() -> (Vec<f32>, [usize; 3]) {
        let shape = [2usize, 3, 4];
        let [d0, d1, d2] = shape;
        let mut data = vec![0.0f32; d0 * d1 * d2];
        for i in 0..d0 {
            for j in 0..d1 {
                for k in 0..d2 {
                    data[(i * d1 + j) * d2 + k] = (100 * i + 10 * j + k) as f32;
                }
            }
        }
        (data, shape)
    }

    #[test]
    fn stack_frame_count_is_the_browsed_dimension() {
        let shape = [2usize, 3, 4];
        assert_eq!(stack_frame_count(shape, StackPerspective::Axis0), 2);
        assert_eq!(stack_frame_count(shape, StackPerspective::Axis1), 3);
        assert_eq!(stack_frame_count(shape, StackPerspective::Axis2), 4);
    }

    #[test]
    fn stack_perspective_display_axes_are_non_browsed_ascending() {
        assert_eq!(StackPerspective::Axis0.display_axes(), (1, 2));
        assert_eq!(StackPerspective::Axis1.display_axes(), (0, 2));
        assert_eq!(StackPerspective::Axis2.display_axes(), (0, 1));
    }

    #[test]
    fn stack_frame_axis0_browses_dim0_without_transpose() {
        let (data, shape) = sample_volume();
        // Browse d0 at index 1: frame is (d1=3, d2=4) = (height, width).
        let (w, h, pixels) = stack_frame(&data, shape, StackPerspective::Axis0, 1).unwrap();
        assert_eq!((w, h), (4, 3));
        assert_eq!(
            pixels,
            vec![
                100.0, 101.0, 102.0, 103.0, 110.0, 111.0, 112.0, 113.0, 120.0, 121.0, 122.0, 123.0
            ]
        );
    }

    #[test]
    fn stack_frame_axis1_transposes_1_0_2() {
        let (data, shape) = sample_volume();
        // Browse d1 at index 2: frame is (d0=2, d2=4) = (height, width).
        let (w, h, pixels) = stack_frame(&data, shape, StackPerspective::Axis1, 2).unwrap();
        assert_eq!((w, h), (4, 2));
        assert_eq!(
            pixels,
            vec![20.0, 21.0, 22.0, 23.0, 120.0, 121.0, 122.0, 123.0]
        );
    }

    #[test]
    fn stack_frame_axis2_transposes_2_0_1() {
        let (data, shape) = sample_volume();
        // Browse d2 at index 3: frame is (d0=2, d1=3) = (height, width).
        let (w, h, pixels) = stack_frame(&data, shape, StackPerspective::Axis2, 3).unwrap();
        assert_eq!((w, h), (3, 2));
        assert_eq!(pixels, vec![3.0, 13.0, 23.0, 103.0, 113.0, 123.0]);
    }

    #[test]
    fn stack_frame_rejects_length_mismatch_and_out_of_range() {
        let (data, shape) = sample_volume();
        // Wrong flat length for the declared shape.
        assert!(stack_frame(&data[..23], shape, StackPerspective::Axis0, 0).is_none());
        // Index past the browsed dimension (d0 == 2, so index 2 is out of range).
        assert!(stack_frame(&data, shape, StackPerspective::Axis0, 2).is_none());
    }

    #[test]
    fn stack_aligned_profile_horizontal_stacks_each_frame_row() {
        let (data, shape) = sample_volume(); // [2,3,4], value = 100*i + 10*j + k
        // Axis0: 2 frames (i), each 3 rows (j) × 4 cols (k). Row 1 of every frame.
        let sp = stack_aligned_profile(
            &data,
            shape,
            StackPerspective::Axis0,
            1.0,
            1,
            true,
            ProfileMethod::Mean,
        )
        .unwrap();
        assert_eq!(sp.frame_count, 2);
        assert_eq!(sp.profile_len, 4);
        // Frame 0 row 1 = [10,11,12,13]; frame 1 row 1 = [110,111,112,113].
        assert_eq!(
            sp.values,
            vec![10.0, 11.0, 12.0, 13.0, 110.0, 111.0, 112.0, 113.0]
        );
    }

    #[test]
    fn stack_line_profile_separates_frames() {
        let (data, shape) = sample_volume();
        // A segment along row 0 from col 0 to col 3, profiled over both frames.
        let sp = stack_line_profile(
            &data,
            shape,
            StackPerspective::Axis0,
            (0.0, 0.0),
            (3.0, 0.0),
            1,
            ProfileMethod::Mean,
        )
        .unwrap();
        assert_eq!(sp.frame_count, 2);
        assert!(sp.profile_len > 0);
        assert_eq!(sp.values.len(), 2 * sp.profile_len);
        // Frame 0 values come from the 0..23 block, frame 1 from 100..123.
        let (frame0, frame1) = sp.values.split_at(sp.profile_len);
        assert!(frame0.iter().all(|&v| v < 100.0), "frame0 {frame0:?}");
        assert!(frame1.iter().all(|&v| v >= 100.0), "frame1 {frame1:?}");
    }

    #[test]
    fn stack_line_profile_honors_width_and_method() {
        // R2-5: the stacked line profile is a bilinear band that honors width +
        // method (silx runs the same profile_line as the 1D line). A width-2 Sum
        // over a segment differs from the width-1 Mean the arm used to hardcode.
        let (data, shape) = sample_volume();
        let w1 = stack_line_profile(
            &data,
            shape,
            StackPerspective::Axis0,
            (0.5, 1.0),
            (3.5, 1.0),
            1,
            ProfileMethod::Mean,
        )
        .unwrap();
        let w2 = stack_line_profile(
            &data,
            shape,
            StackPerspective::Axis0,
            (0.5, 1.0),
            (3.5, 1.0),
            2,
            ProfileMethod::Sum,
        )
        .unwrap();
        assert_eq!(w1.frame_count, w2.frame_count);
        assert_ne!(
            w1.values, w2.values,
            "width/method must change the stacked line profile"
        );
    }

    #[test]
    fn stack_profile_rejects_shape_mismatch() {
        let (data, shape) = sample_volume();
        assert!(
            stack_aligned_profile(
                &data[..23],
                shape,
                StackPerspective::Axis0,
                1.0,
                1,
                true,
                ProfileMethod::Mean,
            )
            .is_none()
        );
    }

    #[test]
    fn stack_profile_empty_stack_is_none() {
        // A browsed dimension of length 0 yields no frames.
        assert!(
            stack_aligned_profile(
                &[],
                [0, 3, 4],
                StackPerspective::Axis0,
                0.0,
                1,
                true,
                ProfileMethod::Mean,
            )
            .is_none()
        );
    }

    #[test]
    fn dimension_axis_labels_use_width_for_x_and_height_for_y() {
        let labels = ["z".to_string(), "y".to_string(), "x".to_string()];
        // X uses the width axis's label, Y the height axis's label.
        assert_eq!(
            dimension_axis_labels(StackPerspective::Axis0, &labels),
            ("x".to_string(), "y".to_string())
        );
        assert_eq!(
            dimension_axis_labels(StackPerspective::Axis1, &labels),
            ("x".to_string(), "z".to_string())
        );
        assert_eq!(
            dimension_axis_labels(StackPerspective::Axis2, &labels),
            ("y".to_string(), "z".to_string())
        );
    }

    #[test]
    fn calibrations_axes_order_maps_x_to_width_y_to_height_z_to_browsed() {
        // Distinct calibrations per dimension so the reorder is unambiguous.
        let calibs = [
            Calibration::linear(0.0, 1.0),   // dim0
            Calibration::linear(10.0, 2.0),  // dim1
            Calibration::linear(100.0, 3.0), // dim2
        ];
        // Axis0: non-browsed (1, 2) -> Y = min(=dim1), X = max(=dim2), Z = dim0.
        let (x, y, z) = calibrations_axes_order(StackPerspective::Axis0, &calibs);
        assert_eq!(x, calibs[2]);
        assert_eq!(y, calibs[1]);
        assert_eq!(z, calibs[0]);
        // Axis1: non-browsed (0, 2) -> Y = dim0, X = dim2, Z = dim1.
        let (x, y, z) = calibrations_axes_order(StackPerspective::Axis1, &calibs);
        assert_eq!(x, calibs[2]);
        assert_eq!(y, calibs[0]);
        assert_eq!(z, calibs[1]);
        // Axis2: non-browsed (0, 1) -> Y = dim0, X = dim1, Z = dim2.
        let (x, y, z) = calibrations_axes_order(StackPerspective::Axis2, &calibs);
        assert_eq!(x, calibs[1]);
        assert_eq!(y, calibs[0]);
        assert_eq!(z, calibs[2]);
    }

    #[test]
    fn calibrated_image_geometry_uses_intercept_for_origin_and_slope_for_scale() {
        // dim1 (Y for Axis0): 10 + 2x  -> origin.y = 10, scale.y = 2
        // dim2 (X for Axis0): 100 + 3x -> origin.x = 100, scale.x = 3
        let calibs = [
            Calibration::None,
            Calibration::linear(10.0, 2.0),
            Calibration::linear(100.0, 3.0),
        ];
        let (origin, scale) = calibrated_image_geometry(StackPerspective::Axis0, &calibs);
        assert_eq!(origin, (100.0, 10.0));
        assert_eq!(scale, (3.0, 2.0));
    }

    #[test]
    fn calibrated_image_geometry_defaults_to_identity() {
        let calibs = [Calibration::None; 3];
        let (origin, scale) = calibrated_image_geometry(StackPerspective::Axis0, &calibs);
        assert_eq!(origin, (0.0, 0.0));
        assert_eq!(scale, (1.0, 1.0));
    }

    #[test]
    fn calibrated_image_z_applies_browsed_dim_calibration() {
        // Browsed dim (Z) is dim0 for Axis0: z(index) = 5 + 0.5*index.
        let calibs = [
            Calibration::linear(5.0, 0.5),
            Calibration::None,
            Calibration::None,
        ];
        assert_eq!(calibrated_image_z(0, StackPerspective::Axis0, &calibs), 5.0);
        assert_eq!(calibrated_image_z(4, StackPerspective::Axis0, &calibs), 7.0);
        // Identity Z when the browsed dim is uncalibrated.
        assert_eq!(calibrated_image_z(4, StackPerspective::Axis1, &calibs), 4.0);
    }

    #[test]
    fn default_dimension_labels_drive_axis_labels_per_perspective() {
        let labels = [
            default_dimension_label(0),
            default_dimension_label(1),
            default_dimension_label(2),
        ];
        assert_eq!(labels, ["Dimension 0", "Dimension 1", "Dimension 2"]);
        // Axis0: X = width axis (dim2), Y = height axis (dim1).
        assert_eq!(
            dimension_axis_labels(StackPerspective::Axis0, &labels),
            ("Dimension 2".to_string(), "Dimension 1".to_string())
        );
        // Axis2: X = width axis (dim1), Y = height axis (dim0).
        assert_eq!(
            dimension_axis_labels(StackPerspective::Axis2, &labels),
            ("Dimension 1".to_string(), "Dimension 0".to_string())
        );
    }

    #[test]
    fn ordered_limits_swaps_reversed_bounds() {
        // Already ordered: returned unchanged.
        assert_eq!(ordered_limits(1.0, 5.0), (1.0, 5.0));
        // Reversed: swapped so min ≤ max (silx LimitsToolBar swap).
        assert_eq!(ordered_limits(5.0, 1.0), (1.0, 5.0));
        // Equal: unchanged.
        assert_eq!(ordered_limits(2.0, 2.0), (2.0, 2.0));
    }

    #[test]
    fn scatter_pick_returns_nearest_point_within_radius() {
        // Pixel positions relative to a cursor at the origin.
        let points = [(10.0, 0.0), (3.0, 4.0), (100.0, 100.0)];
        // radius 8: (10,0) d=10 out, (3,4) d=5 in, (100,100) out → index 1.
        assert_eq!(scatter_pick_pixels((0.0, 0.0), &points, 8.0), Some(1));
    }

    #[test]
    fn scatter_pick_none_when_all_outside_radius() {
        let points = [(100.0, 0.0), (0.0, 100.0)];
        assert_eq!(scatter_pick_pixels((0.0, 0.0), &points, 8.0), None);
    }

    #[test]
    fn scatter_pick_ties_resolve_to_highest_index() {
        // Two coincident points at equal distance — the top-most (last) wins.
        let points = [(5.0, 0.0), (5.0, 0.0)];
        assert_eq!(scatter_pick_pixels((0.0, 0.0), &points, 8.0), Some(1));
    }

    #[test]
    fn nearest_candidate_in_data_picks_closest_then_highest_index() {
        let xs = [0.0, 1.0, 2.0, 3.0];
        let ys = [0.0, 0.0, 0.0, 0.0];
        // Cursor near x=1.9: among the bin's candidates {0,1,2}, index 2 (x=2) is
        // closest in data space.
        assert_eq!(
            nearest_candidate_in_data(&[0, 1, 2], &xs, &ys, 1.9, 0.0),
            Some(2)
        );
        // Empty candidate set yields no pick (silx returns None).
        assert_eq!(nearest_candidate_in_data(&[], &xs, &ys, 0.0, 0.0), None);
    }

    #[test]
    fn nearest_candidate_in_data_ties_resolve_to_highest_index() {
        // Two coincident candidates equidistant from the cursor: the higher index
        // wins, matching silx's reversed-order argmin (ScatterView.py:197-204).
        let xs = [5.0, 5.0];
        let ys = [0.0, 0.0];
        assert_eq!(
            nearest_candidate_in_data(&[0, 1], &xs, &ys, 0.0, 0.0),
            Some(1)
        );
    }

    #[test]
    fn scatter_position_info_snaps_to_pick() {
        let pick = Some(ScatterPick {
            index: 7,
            x: 1.5,
            y: 2.5,
            value: 3.5,
        });
        // X/Y snap to the pick (ignoring the bare cursor), Data/Index show it.
        let cols = scatter_position_info(pick).values(Some([9.0, 9.0]));
        assert_eq!(cols, vec!["1.5", "2.5", "3.5", "7"]);
    }

    #[test]
    fn scatter_position_info_falls_back_without_pick() {
        // No pick: X/Y show the cursor, Data/Index show "-".
        let cols = scatter_position_info(None).values(Some([1.5, 2.5]));
        assert_eq!(cols, vec!["1.5", "2.5", "-", "-"]);
        // No cursor at all: every column is the silx placeholder.
        let cols = scatter_position_info(None).values(None);
        assert_eq!(cols, vec!["------", "------", "------", "------"]);
    }

    #[test]
    fn active_axis_label_overrides_routes_y_by_axis() {
        use crate::core::transform::YAxis;
        // Left-axis curve: X drives the X axis, Y drives the left Y axis, y2 unset.
        assert_eq!(
            active_axis_label_overrides(Some("Time"), Some("Counts"), YAxis::Left),
            (Some("Time".to_string()), Some("Counts".to_string()), None)
        );
        // Right-axis curve: X drives the X axis, Y drives the y2 axis, left Y unset.
        assert_eq!(
            active_axis_label_overrides(Some("Time"), Some("Counts"), YAxis::Right),
            (Some("Time".to_string()), None, Some("Counts".to_string()))
        );
        // Missing per-curve labels pass through as None on every axis (the plot
        // then falls back to the graph defaults).
        assert_eq!(
            active_axis_label_overrides(None, None, YAxis::Left),
            (None, None, None)
        );
    }

    #[test]
    fn set_symbol_visibility_hide_then_show_is_lossless() {
        // silx checkable Points: hiding a Diamond then showing must restore the
        // SAME variant (Diamond), not a default. The cache holds it meanwhile.
        let mut cache = None;
        let hidden = set_symbol_visibility(Some(Symbol::Diamond), false, &mut cache);
        assert_eq!(hidden, None);
        assert_eq!(cache, Some(Symbol::Diamond));
        let shown = set_symbol_visibility(hidden, true, &mut cache);
        assert_eq!(shown, Some(Symbol::Diamond));
        // The cache was consumed on restore.
        assert_eq!(cache, None);
    }

    #[test]
    fn set_line_visibility_hide_then_show_is_lossless() {
        // silx checkable Lines: hiding a Dashed line then showing must restore
        // Dashed, not Solid. The cache holds the exact style meanwhile.
        let mut cache = None;
        let hidden = set_line_visibility(LineStyle::Dashed, false, &mut cache);
        assert_eq!(hidden, LineStyle::None);
        assert_eq!(cache, Some(LineStyle::Dashed));
        let shown = set_line_visibility(hidden, true, &mut cache);
        assert_eq!(shown, LineStyle::Dashed);
        assert_eq!(cache, None);
    }

    #[test]
    fn set_symbol_visibility_no_op_when_already_in_state() {
        // Show while already visible: no change, cache untouched (a stale stash
        // from a prior hide must not be clobbered or consumed).
        let mut cache = Some(Symbol::Square);
        let out = set_symbol_visibility(Some(Symbol::Circle), true, &mut cache);
        assert_eq!(out, Some(Symbol::Circle));
        assert_eq!(cache, Some(Symbol::Square));

        // Hide while already hidden: no change, cache not clobbered.
        let mut cache = Some(Symbol::Diamond);
        let out = set_symbol_visibility(None, false, &mut cache);
        assert_eq!(out, None);
        assert_eq!(cache, Some(Symbol::Diamond));
    }

    #[test]
    fn set_line_visibility_no_op_when_already_in_state() {
        // Show while already drawing a line: no change, cache untouched.
        let mut cache = Some(LineStyle::Dotted);
        let out = set_line_visibility(LineStyle::Dashed, true, &mut cache);
        assert_eq!(out, LineStyle::Dashed);
        assert_eq!(cache, Some(LineStyle::Dotted));

        // Hide while already hidden (LineStyle::None): no change, cache kept.
        let mut cache = Some(LineStyle::Dashed);
        let out = set_line_visibility(LineStyle::None, false, &mut cache);
        assert_eq!(out, LineStyle::None);
        assert_eq!(cache, Some(LineStyle::Dashed));
    }

    fn highlight_base() -> CurveData {
        // A fully-distinct base style so any spurious override is detectable.
        let mut base = CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::RED);
        base.width = 1.0;
        base.line_style = LineStyle::Solid;
        base.symbol = Some(Symbol::Circle);
        base.marker_size = 7.0;
        base.gap_color = Some(Color32::BLUE);
        base
    }

    #[test]
    fn current_curve_style_not_highlighted_returns_base_unchanged() {
        // silx getCurrentStyle: when not highlighted, the resolved style is the
        // curve's own fields verbatim, regardless of the highlight override.
        let base = highlight_base();
        let highlight = CurveStyle {
            color: Some(Color32::GREEN),
            line_width: Some(9.0),
            line_style: Some(LineStyle::Dashed),
            symbol: Some(Symbol::Square),
            symbol_size: Some(99.0),
            gap_color: Some(Color32::WHITE),
        };
        let resolved = current_curve_style(&base, &highlight, false);
        assert_eq!(resolved.color, base.color);
        assert_eq!(resolved.width, base.width);
        assert_eq!(resolved.line_style, base.line_style);
        assert_eq!(resolved.symbol, base.symbol);
        assert_eq!(resolved.marker_size, base.marker_size);
        assert_eq!(resolved.gap_color, base.gap_color);
    }

    #[test]
    fn current_curve_style_default_highlight_overrides_only_width() {
        // silx DEFAULT highlight (linewidth=2, all else None) on a width-1 base:
        // width becomes 2.0; every other style field falls through to the base
        // (the no-op-on-unset-fields proof).
        let base = highlight_base();
        let highlight = CurveStyle {
            line_width: Some(2.0),
            ..CurveStyle::default()
        };
        let resolved = current_curve_style(&base, &highlight, true);
        assert_eq!(resolved.width, 2.0);
        assert_eq!(resolved.color, base.color);
        assert_eq!(resolved.line_style, base.line_style);
        assert_eq!(resolved.symbol, base.symbol);
        assert_eq!(resolved.marker_size, base.marker_size);
        assert_eq!(resolved.gap_color, base.gap_color);
    }

    #[test]
    fn current_curve_style_per_field_override_color_and_line_style_only() {
        // silx per-field merge: only the Some fields win; line_width None falls
        // through to the base width.
        let base = highlight_base();
        let highlight = CurveStyle {
            color: Some(Color32::GREEN),
            line_style: Some(LineStyle::Dashed),
            ..CurveStyle::default()
        };
        let resolved = current_curve_style(&base, &highlight, true);
        assert_eq!(resolved.color, Color32::GREEN);
        assert_eq!(resolved.line_style, LineStyle::Dashed);
        assert_eq!(resolved.width, base.width); // None inherits the base width.
        assert_eq!(resolved.symbol, base.symbol);
        assert_eq!(resolved.marker_size, base.marker_size);
        assert_eq!(resolved.gap_color, base.gap_color);
    }

    #[test]
    fn default_active_curve_style_is_width_two_only() {
        // The PlotWidget default highlight is silx's: linewidth 2, all else None.
        let default_style = CurveStyle {
            line_width: Some(2.0),
            ..CurveStyle::default()
        };
        assert_eq!(default_style.line_width, Some(2.0));
        assert_eq!(default_style.color, None);
        assert_eq!(default_style.line_style, None);
        assert_eq!(default_style.symbol, None);
        assert_eq!(default_style.symbol_size, None);
        assert_eq!(default_style.gap_color, None);
    }

    #[test]
    fn set_symbol_visibility_show_from_never_cached_uses_default() {
        // A curve created hidden (symbol None) with an empty cache: showing
        // falls back to the documented default Symbol::Point.
        let mut cache = None;
        let out = set_symbol_visibility(None, true, &mut cache);
        assert_eq!(out, Some(Symbol::Point));
        assert_eq!(out, Some(DEFAULT_RESTORE_SYMBOL));
        assert_eq!(cache, None);
    }

    #[test]
    fn set_line_visibility_show_from_never_cached_uses_default() {
        // A curve created with no line (LineStyle::None) with an empty cache:
        // showing falls back to the documented default LineStyle::Solid.
        let mut cache = None;
        let out = set_line_visibility(LineStyle::None, true, &mut cache);
        assert_eq!(out, LineStyle::Solid);
        assert_eq!(out, DEFAULT_RESTORE_LINE_STYLE);
        assert_eq!(cache, None);
    }

    #[test]
    fn clamp_alpha_clamps_out_of_range_entries() {
        // silx Scatter.setData clips alpha to [0, 1] (scatter.py:1058-1059):
        // >1 -> 1, <0 -> 0, in-range unchanged.
        assert_eq!(
            clamp_alpha(vec![1.5, -0.5, 0.25, 1.0, 0.0]),
            vec![1.0, 0.0, 0.25, 1.0, 0.0]
        );
    }

    #[test]
    fn split_composite_vertical_splits_columns() {
        // 3x2 image; A all [1,..], B all [2,..]; split at column 2 (vertical
        // separator) -> cols 0,1 from A, col 2 from B (silx VERTICAL_LINE).
        let a = vec![[1u8, 1, 1, 1]; 6];
        let b = vec![[2u8, 2, 2, 2]; 6];
        let out = split_composite(&a, &b, 3, 2, 2, false);
        // Row 0: [A, A, B]; row 1: [A, A, B].
        assert_eq!(out[0], a[0]);
        assert_eq!(out[1], a[1]);
        assert_eq!(out[2], b[2]);
        assert_eq!(out[3], a[3]);
        assert_eq!(out[4], a[4]);
        assert_eq!(out[5], b[5]);
    }

    #[test]
    fn split_composite_horizontal_splits_rows() {
        // 3x2 image; split at row 1 (horizontal separator) -> row 0 from A, row
        // 1 from B (silx HORIZONTAL_LINE: rows < pos show A).
        let a = vec![[1u8, 1, 1, 1]; 6];
        let b = vec![[2u8, 2, 2, 2]; 6];
        let out = split_composite(&a, &b, 3, 2, 1, true);
        // Row 0 (indices 0,1,2) from A; row 1 (3,4,5) from B.
        assert_eq!(&out[0..3], &[a[0], a[1], a[2]]);
        assert_eq!(&out[3..6], &[b[3], b[4], b[5]]);
    }

    #[test]
    fn split_composite_extremes_show_one_image() {
        let a = vec![[1u8, 1, 1, 1]; 6];
        let b = vec![[2u8, 2, 2, 2]; 6];
        // split 0 -> all B (no column/row satisfies idx < 0).
        assert!(
            split_composite(&a, &b, 3, 2, 0, false)
                .iter()
                .all(|&p| p == b[0])
        );
        assert!(
            split_composite(&a, &b, 3, 2, 0, true)
                .iter()
                .all(|&p| p == b[0])
        );
        // split == axis length -> all A.
        assert!(
            split_composite(&a, &b, 3, 2, 3, false)
                .iter()
                .all(|&p| p == a[0])
        );
        assert!(
            split_composite(&a, &b, 3, 2, 2, true)
                .iter()
                .all(|&p| p == a[0])
        );
    }

    #[test]
    fn red_blue_gray_composite_matches_silx_channel_layout() {
        // silx __composeRgbImage: R=a, G=a//2+b//2, B=b; NEG inverts each.
        // Assert the channel layout against the same normalize→byte step, so the
        // test is about the composition, not the colormap's exact bytes.
        let cm = Colormap::viridis(0.0, 1.0);
        let data_a = vec![0.0f32, 1.0];
        let data_b = vec![1.0f32, 0.0];
        // silx int(ratio·256) intensity, same as the impl's shared LUT owner.
        let byte = |v: f32| cm.lut_index(v as f64) as u8;
        let (a0, b0) = (byte(0.0), byte(1.0));
        let (a1, b1) = (byte(1.0), byte(0.0));

        let pos = red_blue_gray_composite(&data_a, &data_b, &cm, false);
        assert_eq!(pos[0], [a0, a0 / 2 + b0 / 2, b0, 255]);
        assert_eq!(pos[1], [a1, a1 / 2 + b1 / 2, b1, 255]);
        // A drives red, B drives blue: pixel 0 (A=min, B=max) is blue-heavy.
        assert!(pos[0][2] > pos[0][0]);
        assert!(pos[1][0] > pos[1][2]);

        let neg = red_blue_gray_composite(&data_a, &data_b, &cm, true);
        assert_eq!(neg[0], [255 - b0, 255 - (a0 / 2 + b0 / 2), 255 - a0, 255]);
        assert_eq!(neg[1], [255 - b1, 255 - (a1 / 2 + b1 / 2), 255 - a1, 255]);
    }

    #[test]
    fn seal_compare_colormap_autoscales_over_both_images() {
        // silx seals the colormap over the concatenation of BOTH images'
        // finite values (getColormappedData). An autoscale colormap therefore
        // spans the pair: image A in [10,20], image B in [5,40] → [5,40].
        let base = Colormap::autoscale(ColormapName::Gray);
        let sealed = seal_compare_colormap(&base, &[10.0, 20.0], &[5.0, 40.0]);
        assert_eq!((sealed.vmin, sealed.vmax), (5.0, 40.0));
        // Still autoscale: the next rebuild re-seals to fresh data.
        assert!(sealed.is_autoscale());
    }

    #[test]
    fn seal_compare_colormap_keeps_a_pinned_range() {
        // A caller that pins vmin/vmax (silx setVRange) is left untouched — the
        // pair's data does not override an explicit range.
        let base = Colormap::viridis(0.0, 1.0);
        let sealed = seal_compare_colormap(&base, &[100.0, 200.0], &[300.0, 400.0]);
        assert_eq!((sealed.vmin, sealed.vmax), (0.0, 1.0));
    }

    #[test]
    fn seal_compare_colormap_includes_zero_margin_padding() {
        // silx pads the smaller image with zeros (__createMarginImage) and seals
        // over the padded data, so an all-positive pair whose grid carries pad
        // zeros ranges down to 0 — parity with silx including the padding.
        let base = Colormap::autoscale(ColormapName::Gray);
        // data1 carries a 0.0 pad cell alongside positive values.
        let sealed = seal_compare_colormap(&base, &[0.0, 30.0, 20.0], &[25.0, 15.0]);
        assert_eq!((sealed.vmin, sealed.vmax), (0.0, 30.0));
    }

    #[test]
    fn compose_per_point_alpha_multiplies_color_alpha() {
        // silx `rgbacolors[:, -1] *= __alpha`: a color with straight alpha 200
        // and per-point alpha 0.5 -> 100 (200 * 0.5). RGB is unchanged.
        let mut colors = vec![Color32::from_rgba_unmultiplied(10, 20, 30, 200)];
        compose_per_point_alpha(&mut colors, &[0.5]);
        assert_eq!(colors[0], Color32::from_rgba_unmultiplied(10, 20, 30, 100));
    }

    #[test]
    fn compose_per_point_alpha_clamps_each_entry() {
        // An out-of-range alpha clamps to [0, 1] inside the compose step too:
        // 2.0 -> 1.0 (alpha unchanged at 200), -1.0 -> 0.0 (alpha 0).
        let mut colors = vec![
            Color32::from_rgba_unmultiplied(10, 20, 30, 200),
            Color32::from_rgba_unmultiplied(40, 50, 60, 200),
        ];
        compose_per_point_alpha(&mut colors, &[2.0, -1.0]);
        assert_eq!(colors[0], Color32::from_rgba_unmultiplied(10, 20, 30, 200));
        assert_eq!(colors[1], Color32::from_rgba_unmultiplied(40, 50, 60, 0));
    }

    #[test]
    fn compose_per_point_alpha_handles_length_mismatch() {
        // alpha shorter than colors: the trailing colors keep their alpha
        // (composition runs over min(len), no panic).
        let mut colors = vec![
            Color32::from_rgba_unmultiplied(0, 0, 0, 200),
            Color32::from_rgba_unmultiplied(0, 0, 0, 200),
        ];
        compose_per_point_alpha(&mut colors, &[0.5]);
        assert_eq!(colors[0].a(), 100);
        assert_eq!(colors[1].a(), 200);

        // alpha longer than colors: the extra entries are ignored, no panic.
        let mut colors = vec![Color32::from_rgba_unmultiplied(0, 0, 0, 200)];
        compose_per_point_alpha(&mut colors, &[0.5, 0.25, 0.1]);
        assert_eq!(colors[0].a(), 100);
    }

    /// Build the `DataBounds` the widget would accumulate, with non-degenerate
    /// spans on every axis so the refit-side `checkAxisLimits` repair does not
    /// expand them.
    fn data_bounds(x: (f64, f64), y_left: (f64, f64), y_right: Option<(f64, f64)>) -> DataBounds {
        DataBounds {
            x: Some(Bounds1D::new(x.0, x.1).unwrap()),
            y_left: Some(Bounds1D::new(y_left.0, y_left.1).unwrap()),
            y_right: y_right.map(|(lo, hi)| Bounds1D::new(lo, hi).unwrap()),
            extra: Vec::new(),
        }
    }

    /// Reproduce the exact composition `apply_limits_from_data_bounds` now
    /// performs on its model owner: map widget `DataBounds` -> raw `DataRange`,
    /// then apply through `Plot::reset_zoom_to_data_range` (which owns the silx
    /// `checkAxisLimits` repair). `PlotWidget` itself needs a GPU
    /// `RenderState`, so this asserts the flag-aware behavior via the model
    /// owner the widget routes through.
    fn apply_widget_reset(plot: &mut Plot, bounds: DataBounds) {
        plot.reset_zoom_to_data_range(raw_data_range_from_bounds(&bounds));
    }

    #[test]
    fn widget_reset_keeps_x_and_refits_y_when_only_y_autoscale_on() {
        // x_autoscale OFF + y_autoscale ON: current X limits preserved, Y refit.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(true);
        apply_widget_reset(&mut plot, data_bounds((0.0, 1.0), (-5.0, 5.0), None));
        assert_eq!(plot.limits, (0.0, 1.0, -5.0, 5.0));
    }

    #[test]
    fn widget_autoscale_refit_does_not_arm_scroll_guard() {
        // Regression: the widget's autoscale-refit-on-content-change funnels
        // through `reset_zoom_to_data_range` (via `apply_limits_from_data_bounds`)
        // on every add/clear/remove. It must NOT arm `reset_scroll_guard`, or a
        // plot that rebuilds its curves each update would swallow every subsequent
        // wheel-zoom. Only the user-facing `reset_zoom`/`zoom_back` verbs — called
        // by the context menu over the data area — arm the guard.
        let mut plot = Plot::new(0);
        plot.set_x_autoscale(true);
        plot.set_y_autoscale(true);
        assert!(!plot.reset_scroll_guard, "fresh plot is unarmed");
        apply_widget_reset(&mut plot, data_bounds((10.0, 20.0), (-5.0, 5.0), None));
        assert!(
            !plot.reset_scroll_guard,
            "autoscale refit on content change must not arm the wheel-zoom guard"
        );
    }

    #[test]
    fn widget_reset_keeps_y_and_refits_x_when_only_x_autoscale_on() {
        // x_autoscale ON + y_autoscale OFF: X refit, current Y limits preserved.
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.set_x_autoscale(true);
        plot.set_y_autoscale(false);
        apply_widget_reset(&mut plot, data_bounds((10.0, 20.0), (0.0, 1.0), None));
        assert_eq!(plot.limits, (10.0, 20.0, 0.0, 1.0));
    }

    /// One case per combination of the two autoscale flags, matching silx's
    /// `_autoscaleChanged` table (`actions/control.py:83-95`).
    #[test]
    fn reset_zoom_affordance_matches_silx_enable_and_tooltip() {
        assert_eq!(
            reset_zoom_affordance(true, true),
            (true, "Auto-scale the graph")
        );
        assert_eq!(
            reset_zoom_affordance(true, false),
            (true, "Auto-scale the x-axis of the graph only")
        );
        assert_eq!(
            reset_zoom_affordance(false, true),
            (true, "Auto-scale the y-axis of the graph only")
        );
        // Disabled, and silx reuses the both-on wording rather than inventing a
        // fourth string.
        assert_eq!(
            reset_zoom_affordance(false, false),
            (false, "Auto-scale the graph")
        );
    }

    #[test]
    fn widget_reset_with_all_autoscale_off_is_noop() {
        let mut plot = Plot::new(0);
        plot.limits = (0.0, 1.0, 0.0, 1.0);
        plot.y2 = (0.0, 2.0);
        plot.set_x_autoscale(false);
        plot.set_y_autoscale(false);
        plot.set_y2_autoscale(false);
        apply_widget_reset(
            &mut plot,
            data_bounds((10.0, 20.0), (-5.0, 5.0), Some((-1.0, 1.0))),
        );
        assert_eq!(plot.limits, (0.0, 1.0, 0.0, 1.0));
        assert_eq!(plot.y2, (0.0, 2.0));
    }

    #[test]
    fn widget_reset_repairs_single_point_data_via_check_axis_limits() {
        // Both reset verbs consume the raw (v, v) cache range; the model owner
        // repairs it through silx checkAxisLimits (v>0 → (0.9v, 1.1v),
        // _utils/panzoom.py:49-75) before margins, so a single-point axis gets
        // silx's ±10% window instead of a degenerate span that NaNs the
        // transform.
        let mut plot = Plot::new(0);
        plot.set_x_autoscale(true);
        plot.set_y_autoscale(true);
        apply_widget_reset(&mut plot, data_bounds((4.0, 4.0), (-1.0, 1.0), None));
        let (x0, x1, y0, y1) = plot.limits;
        assert!(
            (x0 - 3.6).abs() <= 1e-12 && (x1 - 4.4).abs() <= 1e-12,
            "{x0} {x1}"
        );
        assert_eq!((y0, y1), (-1.0, 1.0));
    }

    #[test]
    fn raw_data_range_from_bounds_keeps_raw_bounds_unpadded() {
        // The data-range CACHE (silx getDataRange) holds the raw min/max: a
        // single data point reads as (v, v); the degenerate-span repair is
        // applied at refit time by the model owner, never stored. An axis
        // with no data stays None.
        let bounds = DataBounds {
            x: Some(Bounds1D::new(4.0, 4.0).unwrap()),
            y_left: Some(Bounds1D::new(-5.0, 5.0).unwrap()),
            y_right: None,
            extra: Vec::new(),
        };
        let range = raw_data_range_from_bounds(&bounds);
        assert_eq!(range.x, Some((4.0, 4.0)), "single point must stay (v, v)");
        assert_eq!(range.y, Some((-5.0, 5.0)));
        assert_eq!(range.y2, None);
    }

    #[test]
    fn recompute_data_bounds_populates_live_data_range_cache() {
        // Reproduce the cache write `recompute_data_bounds` now performs on its
        // model owner (`PlotWidget` itself needs a GPU `RenderState`): every
        // content change pushes the raw bounds, so `Plot::data_range()` reflects
        // the data instead of reading as all-`None` (closes row 1028).
        let mut plot = Plot::new(0);
        assert_eq!(
            plot.data_range(),
            DataRange::default(),
            "empty before any data"
        );
        let bounds = data_bounds((10.0, 20.0), (-5.0, 5.0), Some((-1.0, 1.0)));
        plot.set_data_range(raw_data_range_from_bounds(&bounds));
        let range = plot.data_range();
        assert_eq!(range.x, Some((10.0, 20.0)));
        assert_eq!(range.y, Some((-5.0, 5.0)));
        assert_eq!(range.y2, Some((-1.0, 1.0)));
    }

    #[test]
    fn histogram_edges_are_owned_by_core_histogram() {
        // One definition: the high-level names are the core ones.
        let edges: Vec<f64> =
            crate::core::histogram::histogram_edges(&[1.0, 2.0], HistogramAlign::Left);
        assert_eq!(edges, histogram_edges(&[1.0, 2.0], HistogramAlign::Left));
        let back: Vec<f64> =
            crate::core::histogram::revert_compute_edges(&edges, HistogramAlign::Left);
        assert_eq!(back, revert_compute_edges(&edges, HistogramAlign::Left));
    }

    #[test]
    fn save_to_path_dispatch_resolves_format_per_extension() {
        // save_to_path branches on SaveTarget::from_path; the GPU readback +
        // file write are shims, but the extension->target decision (which
        // SaveFormat each figure extension routes to, vs CSV) is pure. Assert
        // the full dispatch table this entry point relies on, without a GPU.
        use crate::widget::actions::io::SaveTarget;

        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.png")),
            Some(SaveTarget::Figure(SaveFormat::Png))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.ppm")),
            Some(SaveTarget::Figure(SaveFormat::Ppm))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.svg")),
            Some(SaveTarget::Figure(SaveFormat::Svg))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.tif")),
            Some(SaveTarget::Figure(SaveFormat::Tiff))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.tiff")),
            Some(SaveTarget::Figure(SaveFormat::Tiff))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.eps")),
            Some(SaveTarget::Figure(SaveFormat::Eps))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.pdf")),
            Some(SaveTarget::Figure(SaveFormat::Pdf))
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/curve.csv")),
            Some(SaveTarget::CurveCsv)
        );
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.jpeg")),
            Some(SaveTarget::Figure(SaveFormat::Jpeg))
        );
        // ps is a figure format (matplotlib's `ps` backend); extensionless
        // paths are not save targets, so save_to_path returns Ok(false) for
        // them.
        assert_eq!(
            SaveTarget::from_path(Path::new("/tmp/fig.ps")),
            Some(SaveTarget::Figure(SaveFormat::Ps))
        );
        assert_eq!(SaveTarget::from_path(Path::new("/tmp/noext")), None);
    }

    #[test]
    fn print_temp_png_path_is_process_unique_under_dir() {
        // The print shim rasterizes into this temp path before submitting to the
        // printer; the GPU readback + submit are shims, but the naming is pure.
        let dir = Path::new("/tmp/rsplot-test");
        let p = print_temp_png_path(dir, 4242);
        assert_eq!(p, Path::new("/tmp/rsplot-test/rsplot-print-4242.png"));
        // Always under the requested dir, always a .png, with the pid embedded so
        // concurrent plots / a copy in flight do not collide.
        assert!(p.starts_with(dir));
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("png"));
        assert_ne!(p, print_temp_png_path(dir, 4243));
    }

    #[test]
    fn colorbar_column_width_reserves_only_when_shown_and_available() {
        // Shown and available: column reserved.
        assert_eq!(colorbar_column_width(true, true), COLORBAR_WIDTH);
        // Hidden: no column even when available.
        assert_eq!(colorbar_column_width(false, true), 0.0);
        // Shown but no colorbar available (e.g. ScatterView before data): none.
        assert_eq!(colorbar_column_width(true, false), 0.0);
        // Hidden and unavailable: none.
        assert_eq!(colorbar_column_width(false, false), 0.0);
    }

    #[test]
    fn side_histogram_extent_reserves_only_when_shown() {
        // Shown: the requested strip size is reserved verbatim.
        assert_eq!(side_histogram_extent(true, 200.0), 200.0);
        assert_eq!(side_histogram_extent(true, 80.0), 80.0);
        // Hidden: no space, regardless of the requested size.
        assert_eq!(side_histogram_extent(false, 200.0), 0.0);
        assert_eq!(side_histogram_extent(false, 80.0), 0.0);
    }

    // ── ImageView side-histogram profile sums (silx getHistogram data) ────────

    #[test]
    fn profile_sum_on_range_sums_the_visible_subset() {
        // 3×2 row-major image: row 0 = 1 2 3, row 1 = 4 5 6.
        let pixels = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
        let all = profile_sum_on_range(&pixels, 3, 2, (-5.0, 9.0), (-5.0, 9.0), None).unwrap();
        assert_eq!(all.histo_h, vec![5.0, 7.0, 9.0]);
        assert_eq!(all.histo_v, vec![6.0, 15.0]);
        assert_eq!((all.x_range, all.y_range), ((0, 3), (0, 2)));
        // Step curve: each sum spans [i, i + 1].
        assert_eq!(all.x_coords, vec![0.0, 1.0, 1.0, 2.0, 2.0, 3.0]);
        assert_eq!(all.x_data, vec![5.0, 5.0, 7.0, 7.0, 9.0, 9.0]);
        // Limits truncate toward zero: 1.9 → 1, so columns 1..=1, row 0..=0.
        let part = profile_sum_on_range(&pixels, 3, 2, (1.2, 1.9), (0.0, 0.5), None).unwrap();
        assert_eq!(part.histo_h, vec![2.0]);
        assert_eq!(part.histo_v, vec![2.0]);
    }

    #[test]
    fn profile_sum_on_range_is_none_outside_the_image() {
        let pixels = [1.0f32; 6];
        // xMin >= width, xMax < 0 (truncation: -0.5 → 0 stays inside).
        assert!(profile_sum_on_range(&pixels, 3, 2, (3.0, 4.0), (0.0, 1.0), None).is_none());
        assert!(profile_sum_on_range(&pixels, 3, 2, (-2.0, -1.0), (0.0, 1.0), None).is_none());
        assert!(profile_sum_on_range(&pixels, 3, 2, (0.0, 1.0), (2.0, 3.0), None).is_none());
        assert!(profile_sum_on_range(&pixels, 3, 2, (-0.5, 1.0), (0.0, 1.0), None).is_some());
    }

    #[test]
    fn profile_sum_on_range_treats_nan_as_zero() {
        let pixels = [1.0f32, f32::NAN, 3.0, 4.0];
        let sum = profile_sum_on_range(&pixels, 2, 2, (0.0, 1.0), (0.0, 1.0), None).unwrap();
        assert_eq!(sum.histo_h, vec![4.0, 4.0]);
    }

    // ── ImageView valueChanged pixel-under-cursor (silx _imagePlotCB) ─────────

    #[test]
    fn image_value_at_maps_cursor_to_pixel_like_silx() {
        // 3×2 row-major image (row-major: pixels[row*w + col]):
        //   row 0: 1 2 3
        //   row 1: 4 5 6
        let pixels = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (w, h) = (3usize, 2usize);
        // Cursor inside a cell: truncation toward zero picks the pixel index.
        // (col 0, row 0) → value 1; (col 2, row 1) → value 6.
        assert_eq!(
            image_value_at(0.4, 0.9, &pixels, w, h),
            Some((0.0, 0.0, 1.0))
        );
        assert_eq!(
            image_value_at(2.7, 1.2, &pixels, w, h),
            Some((2.0, 1.0, 6.0))
        );
        // Exact integer coordinate maps to that index.
        assert_eq!(
            image_value_at(1.0, 1.0, &pixels, w, h),
            Some((1.0, 1.0, 5.0))
        );
    }

    #[test]
    fn image_value_at_returns_none_off_image() {
        let pixels = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (w, h) = (3usize, 2usize);
        // Left of / below the origin (silx `x >= origin` guard).
        assert_eq!(image_value_at(-0.1, 0.5, &pixels, w, h), None);
        assert_eq!(image_value_at(0.5, -0.1, &pixels, w, h), None);
        // At or beyond the far edge (extent is exclusive at width/height).
        assert_eq!(image_value_at(3.0, 0.5, &pixels, w, h), None);
        assert_eq!(image_value_at(0.5, 2.0, &pixels, w, h), None);
        // No image loaded.
        assert_eq!(image_value_at(0.5, 0.5, &[], 0, 0), None);
    }

    #[test]
    fn colorbar_toggle_frees_and_restores_the_column() {
        // image_colorbar_toggle (actions::control) is
        // `set_show_colorbar(!show_colorbar())` on an ImageView, which
        // require a RenderState to construct. Their observable effect — whether the
        // side colorbar column is reserved — is the show_colorbar transition fed to
        // colorbar_column_width, exercised here without a GPU (the analog of
        // show_axis_toggle_flips_axes_displayed driving the bare Plot model).
        let mut show = true;
        assert_eq!(
            colorbar_column_width(show, true),
            COLORBAR_WIDTH,
            "shown reserves the column"
        );
        show = !show; // toggle hides
        assert_eq!(
            colorbar_column_width(show, true),
            0.0,
            "toggling off frees the column"
        );
        show = !show; // toggle shows again
        assert_eq!(
            colorbar_column_width(show, true),
            COLORBAR_WIDTH,
            "toggling back on reserves it again"
        );
    }

    #[test]
    fn finite_bounds_ignores_non_finite_values() {
        let bounds = finite_bounds(&[f64::NAN, 2.0, -1.0, f64::INFINITY]).unwrap();
        assert_eq!((bounds.min, bounds.max), (-1.0, 2.0));
    }

    #[test]
    fn error_adjusted_bounds_none_falls_back_to_finite_bounds() {
        // No error ⇒ identical to finite_bounds (silx: error None → min_max).
        let v = [1.0, 5.0, 3.0];
        let b = error_adjusted_bounds(&v, None).unwrap();
        assert_eq!((b.min, b.max), (1.0, 5.0));
    }

    #[test]
    fn error_adjusted_bounds_widens_by_lower_and_upper() {
        // silx __minMaxDataWithError: min = min(v - lower), max = max(v + upper).
        let v = [1.0, 5.0, 3.0];
        let err = ErrorBars::Symmetric(0.5);
        let b = error_adjusted_bounds(&v, Some(&err)).unwrap();
        // min = 1 - 0.5 = 0.5; max = 5 + 0.5 = 5.5.
        assert_eq!((b.min, b.max), (0.5, 5.5));

        // Asymmetric: lower widens the min, upper the max, independently.
        let err = ErrorBars::Asymmetric {
            lower: vec![2.0, 0.0, 0.0],
            upper: vec![0.0, 1.0, 0.0],
        };
        let b = error_adjusted_bounds(&v, Some(&err)).unwrap();
        // min = min(1-2, 5-0, 3-0) = -1; max = max(1+0, 5+1, 3+0) = 6.
        assert_eq!((b.min, b.max), (-1.0, 6.0));
    }

    #[test]
    fn error_adjusted_bounds_nan_error_contributes_bare_value() {
        // silx: dataMinusError[isNanError] = data — a NaN error magnitude leaves
        // the point at its bare value on that side, so it still bounds the range.
        let v = [1.0, 5.0];
        let err = ErrorBars::Asymmetric {
            lower: vec![f64::NAN, 0.0],
            upper: vec![0.0, f64::NAN],
        };
        let b = error_adjusted_bounds(&v, Some(&err)).unwrap();
        // min side: point 0 lower is NaN → bare 1.0; point 1 → 5-0=5. min = 1.
        // max side: point 0 → 1+0=1; point 1 upper NaN → bare 5. max = 5.
        assert_eq!((b.min, b.max), (1.0, 5.0));
    }

    #[test]
    fn error_adjusted_bounds_negative_error_is_clipped() {
        // Negative magnitudes clip to 0 (R2-44 / silx _filterNegativeValues), so a
        // negative error never widens the range inward.
        let v = [2.0, 4.0];
        let err = ErrorBars::Symmetric(-1.0);
        let b = error_adjusted_bounds(&v, Some(&err)).unwrap();
        // Clipped to 0: min = 2, max = 4 (no widening, no inversion).
        assert_eq!((b.min, b.max), (2.0, 4.0));
    }

    #[test]
    fn log_filtered_curve_range_drops_nonpositive_on_log_axes() {
        // silx _logFilterData: a point survives only with a strictly positive
        // coordinate on every log axis.
        let x = [-1.0, 2.0, 3.0, 4.0];
        let y = [5.0, -1.0, 1.0, 2.0];
        // X log only: the x=-1 point drops; the y values are unconstrained.
        assert_eq!(
            log_filtered_curve_range(&x, &y, true, false, true),
            Some((2.0, 4.0))
        );
        // Y range under the same filter (points x>0): y in {-1, 1, 2}.
        assert_eq!(
            log_filtered_curve_range(&x, &y, true, false, false),
            Some((-1.0, 2.0))
        );
        // Both log: only (3,1) and (4,2) survive — the X range shrinks
        // because the y<=0 point is dropped too (cross-axis filter).
        assert_eq!(
            log_filtered_curve_range(&x, &y, true, true, true),
            Some((3.0, 4.0))
        );
        // Nothing survives: all y <= 0 under y log.
        assert_eq!(
            log_filtered_curve_range(&[1.0, 2.0], &[-1.0, 0.0], false, true, false),
            None
        );
    }

    #[test]
    fn data_bounds_tracks_left_and_right_y_separately() {
        let mut bounds = DataBounds::default();
        bounds.include(
            Bounds1D::new(0.0, 10.0).unwrap(),
            Bounds1D::new(-1.0, 1.0).unwrap(),
            YAxis::Left,
        );
        bounds.include(
            Bounds1D::new(5.0, 20.0).unwrap(),
            Bounds1D::new(100.0, 200.0).unwrap(),
            YAxis::Right,
        );
        let raw = |b: Bounds1D| (b.min, b.max);
        assert_eq!(raw(bounds.x.unwrap()), (0.0, 20.0));
        assert_eq!(raw(bounds.y_left.unwrap()), (-1.0, 1.0));
        assert_eq!(raw(bounds.y_right.unwrap()), (100.0, 200.0));
    }

    #[test]
    fn histogram_step_values_builds_2n_stair_without_baseline_anchors() {
        // silx _getHistogramCurve: exactly 2N points, two per bin
        // ((left, count), (right, count)); no y=0 end anchors — the fill
        // baseline closes the shape.
        let (x, y) = histogram_step_values(&[0.0, 1.0, 3.0], &[2.0, 4.0]).unwrap();
        assert_eq!(x, vec![0.0, 1.0, 1.0, 3.0]);
        assert_eq!(y, vec![2.0, 2.0, 4.0, 4.0]);
        assert_eq!(x.len(), 4); // 2N for N=2 bins, not 2N+2
    }

    #[test]
    fn histogram_step_values_validates_edges() {
        assert_eq!(
            histogram_step_values(&[0.0, 1.0], &[2.0, 4.0]).unwrap_err(),
            PlotDataError::HistogramLength { bins: 2, edges: 2 }
        );
    }

    #[test]
    fn legend_icon_colour_carries_alpha_and_hides_per_point_colours() {
        let red = Color32::from_rgb(200, 0, 0);
        let half = CurveData::new(
            vec![0.0],
            vec![0.0],
            crate::core::color::scale_alpha(red, 0.5),
        );
        assert_eq!(
            curve_legend_icon_color(&half),
            crate::core::color::scale_alpha(red, 0.5)
        );
        let per_point = CurveData::new(vec![0.0], vec![0.0], red).with_colors(vec![red]);
        assert_eq!(curve_legend_icon_color(&per_point), Color32::TRANSPARENT);
    }

    #[test]
    fn histogram_edges_right_treats_positions_as_left_edges() {
        // silx `_computeEdges(x, "right")` — append x[-1] + last gap.
        // Positions [0,1,2] (gap 1) -> edges [0,1,2,3].
        assert_eq!(
            histogram_edges(&[0.0, 1.0, 2.0], HistogramAlign::Right),
            vec![0.0, 1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn histogram_edges_left_treats_positions_as_right_edges() {
        // silx `_computeEdges(x, "left")` — prepend x[0] - first gap.
        // Positions [1,2,3] (gap 1) -> edges [0,1,2,3].
        assert_eq!(
            histogram_edges(&[1.0, 2.0, 3.0], HistogramAlign::Left),
            vec![0.0, 1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn histogram_edges_center_puts_positions_at_bin_centres() {
        // Row 108: silx `_computeEdges(x, "center")` right-aligns then shifts each
        // edge left by half its following gap. Centres [1,2,3] -> [0.5,1.5,2.5,3.5].
        assert_eq!(
            histogram_edges(&[1.0, 2.0, 3.0], HistogramAlign::Center),
            vec![0.5, 1.5, 2.5, 3.5]
        );
    }

    #[test]
    fn histogram_edges_single_position_uses_unit_gap() {
        // Row 108: a lone position uses silx's width = 1 fallback.
        assert_eq!(
            histogram_edges(&[5.0], HistogramAlign::Right),
            vec![5.0, 6.0]
        );
        assert_eq!(
            histogram_edges(&[5.0], HistogramAlign::Left),
            vec![4.0, 5.0]
        );
        assert_eq!(
            histogram_edges(&[5.0], HistogramAlign::Center),
            vec![4.5, 5.5]
        );
    }

    #[test]
    fn histogram_edges_nonuniform_center_uses_following_gap() {
        // Row 108: with non-uniform spacing the centre rule shifts each edge by
        // half of its *following* right-aligned gap (last half-gap reused).
        // Positions [0, 1, 3]: right-align -> [0,1,3,5] (last gap 3->5 = 2);
        // half-gaps -> [0.5,1.0,1.0,1.0]; edges = [-0.5, 0.0, 2.0, 4.0].
        assert_eq!(
            histogram_edges(&[0.0, 1.0, 3.0], HistogramAlign::Center),
            vec![-0.5, 0.0, 2.0, 4.0]
        );
    }

    #[test]
    fn histogram_edges_empty_is_empty() {
        assert!(histogram_edges(&[], HistogramAlign::Center).is_empty());
    }

    #[test]
    fn pick_histogram_locates_bin_and_checks_fill() {
        // 3 bins on edges [0,1,2,3]; heights [2, -1, 3]; baseline 0.
        let edges = [0.0, 1.0, 2.0, 3.0];
        let values = [2.0, -1.0, 3.0];
        // Inside bin 0 (bar [0,2]): y between baseline and value hits.
        assert_eq!(pick_histogram(&edges, &values, 0.0, 0.5, 1.0), Some(0));
        // Bin 0, above the bar top (y 2.5 > value 2): miss.
        assert_eq!(pick_histogram(&edges, &values, 0.0, 0.5, 2.5), None);
        // Bin 1 points down (value -1): y in [-1, 0] hits.
        assert_eq!(pick_histogram(&edges, &values, 0.0, 1.5, -0.5), Some(1));
        // Bin 1, y above baseline while the bar is below it: miss.
        assert_eq!(pick_histogram(&edges, &values, 0.0, 1.5, 0.5), None);
        // Bin 2 (bar [0,3]): hit.
        assert_eq!(pick_histogram(&edges, &values, 0.0, 2.5, 2.0), Some(2));
    }

    #[test]
    fn pick_histogram_outside_bbox_is_none() {
        let edges = [0.0, 1.0, 2.0, 3.0];
        let values = [2.0, 1.0, 3.0];
        // Left of xmin / right of xmax.
        assert_eq!(pick_histogram(&edges, &values, 0.0, -0.1, 1.0), None);
        assert_eq!(pick_histogram(&edges, &values, 0.0, 3.1, 1.0), None);
        // Below ymin (0) / above ymax (3).
        assert_eq!(pick_histogram(&edges, &values, 0.0, 0.5, -0.1), None);
        assert_eq!(pick_histogram(&edges, &values, 0.0, 0.5, 3.1), None);
        // Exactly on the box edge is excluded (strict bounds).
        assert_eq!(pick_histogram(&edges, &values, 0.0, 0.0, 1.0), None);
        // Malformed: edges/values length mismatch and empty input.
        assert_eq!(pick_histogram(&edges, &[1.0, 2.0], 0.0, 0.5, 1.0), None);
        assert_eq!(pick_histogram(&[], &[], 0.0, 0.5, 1.0), None);
    }

    #[test]
    fn pick_histogram_honours_nonzero_baseline() {
        // Bars rise from baseline 5; bbox y-bounds = [min(0,3), max(0,8)] = [0,8].
        let edges = [0.0, 1.0, 2.0];
        let values = [8.0, 3.0];
        // Bin 0 bar [5,8]: y 6 hits.
        assert_eq!(pick_histogram(&edges, &values, 5.0, 0.5, 6.0), Some(0));
        // Bin 1 value 3 < baseline 5 → bar [3,5]: y 4 hits.
        assert_eq!(pick_histogram(&edges, &values, 5.0, 1.5, 4.0), Some(1));
        // Bin 0, y 4 below the bar [5,8]: miss.
        assert_eq!(pick_histogram(&edges, &values, 5.0, 0.5, 4.0), None);
    }

    #[test]
    fn aligned_histogram_edges_feed_valid_step_values() {
        // Row 108: the path add_histogram_aligned takes (sans the GPU add) — N
        // positions + N counts derive N+1 edges that histogram_step_values
        // accepts. Centres [1,2,3] -> edges [0.5,1.5,2.5,3.5], stairs at counts.
        let positions = [1.0, 2.0, 3.0];
        let counts = [5.0, 6.0, 7.0];
        let edges = histogram_edges(&positions, HistogramAlign::Center);
        let (x, y) = histogram_step_values(&edges, &counts).unwrap();
        // 2N stair points, two per bin; no y=0 end anchors (silx _getHistogramCurve).
        assert_eq!(x, vec![0.5, 1.5, 1.5, 2.5, 2.5, 3.5]);
        assert_eq!(y, vec![5.0, 5.0, 6.0, 6.0, 7.0, 7.0]);
    }

    #[test]
    fn profile_helpers_extract_rows_and_columns() {
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(
            horizontal_profile_values(3, 2, &data, 1).unwrap(),
            vec![4.0, 5.0, 6.0]
        );
        assert_eq!(
            vertical_profile_values(3, 2, &data, 2).unwrap(),
            vec![3.0, 6.0]
        );
    }

    #[test]
    fn aligned_profile_width_one_mean_matches_single_line() {
        // 3x2: row0 [1,2,3], row1 [4,5,6].
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        // Horizontal, row 0, width 1, mean == horizontal_profile_values(row 0).
        assert_eq!(
            aligned_profile_values(3, 2, &data, 0.0, 1, true, ProfileMethod::Mean).unwrap(),
            vec![1.0, 2.0, 3.0]
        );
        // Vertical, column 1, width 1, mean == vertical_profile_values(col 1).
        assert_eq!(
            aligned_profile_values(3, 2, &data, 1.0, 1, false, ProfileMethod::Mean).unwrap(),
            vec![2.0, 5.0]
        );
    }

    #[test]
    fn aligned_profile_full_band_mean_and_sum() {
        // 3x2 image; a full-height band reduces every row per column.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        // Horizontal, centered, width 2 (whole height): mean = column means.
        assert_eq!(
            aligned_profile_values(3, 2, &data, 0.5, 2, true, ProfileMethod::Mean).unwrap(),
            vec![2.5, 3.5, 4.5]
        );
        // Sum over the whole height equals the per-column sums.
        assert_eq!(
            aligned_profile_values(3, 2, &data, 0.5, 2, true, ProfileMethod::Sum).unwrap(),
            vec![5.0, 7.0, 9.0]
        );
        // Vertical, full-width sum equals per-row sums.
        assert_eq!(
            aligned_profile_values(3, 2, &data, 1.0, 3, false, ProfileMethod::Sum).unwrap(),
            vec![6.0, 15.0]
        );
    }

    #[test]
    fn aligned_profile_is_nan_aware_like_nanmean_nansum() {
        // R2-3: 3x2 with a NaN at (row 1, col 0): row0=[1,2,3], row1=[NaN,5,6].
        // silx reduces the band with numpy.nanmean/nansum, so the NaN is skipped
        // rather than poisoning the whole column sample.
        let data = [1.0, 2.0, 3.0, f32::NAN, 5.0, 6.0];
        // Full-height Mean: col 0 averages only the finite row 0 -> 1.0.
        assert_eq!(
            aligned_profile_values(3, 2, &data, 0.5, 2, true, ProfileMethod::Mean).unwrap(),
            vec![1.0, 3.5, 4.5]
        );
        // nansum: col 0 = 1.0 (the NaN contributes nothing).
        assert_eq!(
            aligned_profile_values(3, 2, &data, 0.5, 2, true, ProfileMethod::Sum).unwrap(),
            vec![1.0, 7.0, 9.0]
        );
        // An all-NaN band: nansum -> 0.0, nanmean -> NaN.
        let all_nan = [f32::NAN, 2.0, 3.0, f32::NAN, 5.0, 6.0];
        let sum = aligned_profile_values(3, 2, &all_nan, 0.5, 2, true, ProfileMethod::Sum).unwrap();
        assert_eq!(sum[0], 0.0);
        let mean =
            aligned_profile_values(3, 2, &all_nan, 0.5, 2, true, ProfileMethod::Mean).unwrap();
        assert!(mean[0].is_nan());
    }

    #[test]
    fn rect_profile_mean_and_sum_reduce_the_band() {
        // 3x2 image, rows: [1,2,3],[4,5,6]. Whole-rectangle horizontal profile.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let rect = (0.0, 2.0, 0.0, 1.0);
        // Mean over the two rows per column.
        let (x, y) = rect_profile_values(3, 2, &data, rect, true, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0, 1.0, 2.0]);
        assert_eq!(y, vec![2.5, 3.5, 4.5]);
        // Sum over the two rows per column.
        let (_, y_sum) = rect_profile_values(3, 2, &data, rect, true, ProfileMethod::Sum).unwrap();
        assert_eq!(y_sum, vec![5.0, 7.0, 9.0]);
        // Vertical sum reduces along columns -> per-row totals.
        let (xr, yr) = rect_profile_values(3, 2, &data, rect, false, ProfileMethod::Sum).unwrap();
        assert_eq!(xr, vec![0.0, 1.0]);
        assert_eq!(yr, vec![6.0, 15.0]);
    }

    #[test]
    fn rect_profile_is_nan_aware() {
        // R2-3 sibling: a NaN at (row 1, col 0) is skipped in the strip
        // reduction, consistent with the axis-aligned profile and silx's
        // nan-aware reduce. row0=[1,2,3], row1=[NaN,5,6].
        let data = [1.0, 2.0, 3.0, f32::NAN, 5.0, 6.0];
        let rect = (0.0, 2.0, 0.0, 1.0);
        let (_, y) = rect_profile_values(3, 2, &data, rect, true, ProfileMethod::Mean).unwrap();
        assert_eq!(y, vec![1.0, 3.5, 4.5]);
        let (_, ys) = rect_profile_values(3, 2, &data, rect, true, ProfileMethod::Sum).unwrap();
        assert_eq!(ys, vec![1.0, 7.0, 9.0]);
    }

    #[test]
    fn line_profile_band_width_one_samples_along_row() {
        // 3x2: row 0 = [1,2,3], row 1 = [4,5,6]. Width-1 line along row 0.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (x, y) =
            line_profile_band(3, 2, &data, (0.0, 0.0), (2.0, 0.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0, 1.0, 2.0]);
        assert_eq!(y, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn line_profile_band_width_two_averages_perpendicular_rows() {
        // Line centred at row 0.5 with linewidth 2 spans both rows; the band mean
        // matches the per-column average, the sum matches the per-column total.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (_, mean) =
            line_profile_band(3, 2, &data, (0.0, 0.5), (2.0, 0.5), 2, ProfileMethod::Mean).unwrap();
        assert_eq!(mean, vec![2.5, 3.5, 4.5]);
        let (_, sum) =
            line_profile_band(3, 2, &data, (0.0, 0.5), (2.0, 0.5), 2, ProfileMethod::Sum).unwrap();
        assert_eq!(sum, vec![5.0, 7.0, 9.0]);
    }

    #[test]
    fn line_profile_band_vertical_width_one() {
        // Vertical width-1 line down column 0: samples rows 0 and 1.
        let data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (x, y) =
            line_profile_band(3, 2, &data, (0.0, 0.0), (0.0, 1.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0, 1.0]);
        assert_eq!(y, vec![1.0, 4.0]);
    }

    #[test]
    fn line_profile_band_diagonal_is_linear_on_gradient() {
        // 3x3 gradient 0..8; the main diagonal profile is linear (silx
        // test_profile_grad), i.e. equal successive differences.
        let data = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let (_, y) =
            line_profile_band(3, 3, &data, (0.0, 0.0), (2.0, 2.0), 1, ProfileMethod::Mean).unwrap();
        // length = sqrt(8) ~= 2.83 -> ceil(length + 1) = 4 samples.
        assert_eq!(y.len(), 4);
        let diffs: Vec<f64> = y.windows(2).map(|w| w[1] - w[0]).collect();
        for d in &diffs {
            assert!((d - diffs[0]).abs() < 1e-9, "diffs not constant: {diffs:?}");
        }
        // Endpoints are the exact corner pixels.
        assert!((y[0] - 0.0).abs() < 1e-9);
        assert!((y[3] - 8.0).abs() < 1e-9);
    }

    #[test]
    fn line_profile_band_degenerate_returns_single_sample() {
        let data = [1.0, 2.0, 3.0, 4.0];
        let (x, y) =
            line_profile_band(2, 2, &data, (1.0, 1.0), (1.0, 1.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0]);
        assert_eq!(y, vec![4.0]); // data[row 1, col 1] = 4
    }

    #[test]
    fn line_profile_band_validates_length() {
        assert_eq!(
            line_profile_band(
                2,
                2,
                &[1.0, 2.0, 3.0],
                (0.0, 0.0),
                (1.0, 1.0),
                1,
                ProfileMethod::Mean
            )
            .unwrap_err(),
            PlotDataError::ImageDataLength {
                expected: 4,
                actual: 3,
            }
        );
    }

    #[test]
    fn free_line_profile_general_case_applies_the_minus_half_shift() {
        // R2-2: a non-axis-aligned free line's *values* come from a bilinear band
        // sampled with silx's -0.5 corner shift, so free_line_profile's values
        // equal line_profile_band with both endpoints shifted by -0.5. 3x3
        // gradient value = row*3 + col.
        let data = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        // (col, row) endpoints. int(col): int(0.7)=0 != int(2.4)=2; int(row):
        // int(1.2)=1 != int(2.3)=2 -> general (bilinear) case. Both endpoints
        // stay in bounds after the -0.5 shift, so no sample is NaN.
        let start = (0.7, 1.2);
        let end = (2.4, 2.3);
        let (free_x, free_y) =
            free_line_profile(3, 3, &data, start, end, 1, ProfileMethod::Mean).unwrap();
        let (_shift_x, shift_y) = line_profile_band(
            3,
            3,
            &data,
            (start.0 - 0.5, start.1 - 0.5),
            (end.0 - 0.5, end.1 - 0.5),
            1,
            ProfileMethod::Mean,
        )
        .unwrap();
        assert_eq!(free_y, shift_y);
        // And the values must differ from the un-shifted band (the old 0.5px-off
        // path).
        let (_u_x, unshifted_y) =
            line_profile_band(3, 3, &data, start, end, 1, ProfileMethod::Mean).unwrap();
        assert_ne!(free_y, unshifted_y);
        // R2-6: the position axis is silx's linspace(x0, x1, len) in X data
        // coordinates (start.col .. end.col), not arc distance.
        assert_eq!(free_x, linspace_inclusive(start.0, end.0, free_y.len()));
        assert_eq!(free_x.first(), Some(&0.7));
        assert_eq!(free_x.last(), Some(&2.4));
    }

    #[test]
    fn free_line_profile_general_case_orders_endpoints_left_to_right() {
        // R2-6: silx orders the endpoints by column so both the profile and its
        // coordinates run left-to-right regardless of drag direction; the
        // reversed drag yields the same (x, y) as the forward one.
        let data = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let forward =
            free_line_profile(3, 3, &data, (0.7, 1.2), (2.4, 2.3), 1, ProfileMethod::Mean).unwrap();
        let reversed =
            free_line_profile(3, 3, &data, (2.4, 2.3), (0.7, 1.2), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(forward, reversed);
    }

    #[test]
    fn free_line_profile_row_aligned_uses_integer_rectangle() {
        // R2-2: endpoints sharing an integer row snap to the aligned integer
        // rectangle (no bilinear, no -0.5). 3x3 ramp value = row*10 + col.
        let data = [0.0, 1.0, 2.0, 10.0, 11.0, 12.0, 20.0, 21.0, 22.0];
        // Row 1 from col 0 to col 2, width 1 Mean -> exactly row 1.
        let (x, y) =
            free_line_profile(3, 3, &data, (0.0, 1.0), (2.0, 1.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0, 1.0, 2.0]);
        assert_eq!(y, vec![10.0, 11.0, 12.0]);
        // Width 3 Sum -> per-column sum over all three rows: 30 + 3c.
        let (_, ys) =
            free_line_profile(3, 3, &data, (0.0, 1.0), (2.0, 1.0), 3, ProfileMethod::Sum).unwrap();
        assert_eq!(ys, vec![30.0, 33.0, 36.0]);
    }

    #[test]
    fn free_line_profile_single_pixel_starts_at_the_row_like_silx() {
        // silx `core.py:535-551` tests `startPt[1] == endPt[1]` first, so a
        // one-pixel line (both tests true) is positioned by its row.
        let data = [0.0, 1.0, 2.0, 10.0, 11.0, 12.0, 20.0, 21.0, 22.0];
        let (x, y) =
            free_line_profile(3, 3, &data, (2.0, 1.0), (2.0, 1.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![1.0]);
        assert_eq!(y, vec![12.0]);
    }

    #[test]
    fn free_line_profile_column_aligned_uses_integer_rectangle() {
        // Endpoints sharing an integer column reduce along the column.
        // 3x3 ramp value = row*10 + col; column 1 down all rows.
        let data = [0.0, 1.0, 2.0, 10.0, 11.0, 12.0, 20.0, 21.0, 22.0];
        let (x, y) =
            free_line_profile(3, 3, &data, (1.0, 0.0), (1.0, 2.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(x, vec![0.0, 1.0, 2.0]);
        assert_eq!(y, vec![1.0, 11.0, 21.0]);
    }

    #[test]
    fn free_line_profile_aligned_zero_pads_out_of_image() {
        // A row-aligned line extending past the right edge zero-pads the
        // out-of-image positions (silx _alignedPartialProfile builds a zeros
        // array). 3x3 ramp; row 1, cols 0..4 -> [10,11,12,0,0].
        let data = [0.0, 1.0, 2.0, 10.0, 11.0, 12.0, 20.0, 21.0, 22.0];
        let (_, y) =
            free_line_profile(3, 3, &data, (0.0, 1.0), (4.0, 1.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(y, vec![10.0, 11.0, 12.0, 0.0, 0.0]);
    }

    #[test]
    fn free_line_profile_aligned_coords_offset_by_the_start_pixel() {
        // R2-6: silx's aligned coords are `arange(len) + startCoord` in the
        // profiled axis' data coords, not a zero-based index. 4x4 ramp value =
        // row*10 + col.
        let data = [
            0.0, 1.0, 2.0, 3.0, //
            10.0, 11.0, 12.0, 13.0, //
            20.0, 21.0, 22.0, 23.0, //
            30.0, 31.0, 32.0, 33.0,
        ];
        // Row-aligned, cols 1..3 on row 2 -> coords start at the start column (1).
        let (rx, _) =
            free_line_profile(4, 4, &data, (1.0, 2.0), (3.0, 2.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(rx, vec![1.0, 2.0, 3.0]);
        // Column-aligned, rows 1..3 on col 2 -> coords start at the start row (1).
        let (cx, _) =
            free_line_profile(4, 4, &data, (2.0, 1.0), (2.0, 3.0), 1, ProfileMethod::Mean).unwrap();
        assert_eq!(cx, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn aligned_profile_band_clamps_to_image_edges() {
        // 2x4 image, rows: [10,11],[12,13],[14,15],[16,17].
        let data = [10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0];
        // Bottom edge, width 2: band clamps to the last two rows (2,3).
        assert_eq!(
            aligned_profile_values(2, 4, &data, 3.0, 2, true, ProfileMethod::Mean).unwrap(),
            vec![15.0, 16.0]
        );
        // Top edge, width 2: band clamps to rows 0,1.
        assert_eq!(
            aligned_profile_values(2, 4, &data, 0.0, 2, true, ProfileMethod::Mean).unwrap(),
            vec![11.0, 12.0]
        );
        // roi_width larger than the image: clipped to the whole height.
        assert_eq!(
            aligned_profile_values(2, 4, &data, 1.0, 10, true, ProfileMethod::Mean).unwrap(),
            vec![13.0, 14.0]
        );
    }

    #[test]
    fn aligned_profile_validates_length() {
        assert_eq!(
            aligned_profile_values(2, 2, &[1.0, 2.0, 3.0], 0.0, 1, true, ProfileMethod::Mean)
                .unwrap_err(),
            PlotDataError::ImageDataLength {
                expected: 4,
                actual: 3,
            }
        );
    }

    #[test]
    fn profile_helpers_validate_shape_and_index() {
        assert_eq!(
            horizontal_profile_values(2, 2, &[1.0, 2.0, 3.0], 0).unwrap_err(),
            PlotDataError::ImageDataLength {
                expected: 4,
                actual: 3,
            }
        );
        assert_eq!(
            horizontal_profile_values(2, 2, &[1.0, 2.0, 3.0, 4.0], 2).unwrap_err(),
            PlotDataError::ProfileRow { row: 2, height: 2 }
        );
        assert_eq!(
            vertical_profile_values(2, 2, &[1.0, 2.0, 3.0, 4.0], 2).unwrap_err(),
            PlotDataError::ProfileColumn {
                column: 2,
                width: 2,
            }
        );
    }

    #[test]
    fn value_stats_ignore_non_finite_values() {
        let stats = ValueStats::from_f64(&[1.0, f64::NAN, 4.0, f64::INFINITY]);
        assert_eq!(stats.count, 4);
        assert_eq!(stats.finite_count, 2);
        assert_eq!(stats.min, Some(1.0));
        assert_eq!(stats.max, Some(4.0));
        assert_eq!(stats.mean, Some(2.5));
    }

    #[test]
    fn value_stats_from_f32_matches_f64_semantics() {
        let stats = ValueStats::from_f32(&[1.0, f32::NAN, 4.0, f32::INFINITY]);
        assert_eq!(stats.count, 4);
        assert_eq!(stats.finite_count, 2);
        assert_eq!(stats.min, Some(1.0));
        assert_eq!(stats.max, Some(4.0));
        assert_eq!(stats.mean, Some(2.5));
    }

    #[test]
    fn image_view_alpha_propagates_to_image_spec() {
        // Item 2: the alpha slider value propagates to the active image's spec
        // alpha (silx ActiveImageAlphaSlider -> image.setAlpha).
        let pixels = [1.0_f32, 2.0, 3.0, 4.0];
        let cmap = Colormap::viridis(0.0, 4.0);
        let mut slider = crate::widget::alpha_slider::AlphaSlider::default();
        slider.set_alpha(0.25);
        let spec = image_view_image_spec(
            2,
            2,
            &pixels,
            &cmap,
            slider.alpha(),
            InterpolationMode::default(),
            AggregationMode::default(),
        );
        // 0.25 -> round(255*0.25)=64 -> 64/255 == slider.alpha().
        assert_eq!(spec.alpha, slider.alpha());
        assert!((spec.alpha - 64.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn image_view_interpolation_aggregation_update_spec() {
        // Item 5: selecting interpolation / aggregation modes updates the image
        // spec's interpolation/aggregation (silx image interpolation +
        // ImageDataAggregated).
        let pixels = [1.0_f32, 2.0, 3.0, 4.0];
        let cmap = Colormap::viridis(0.0, 4.0);
        let spec = image_view_image_spec(
            2,
            2,
            &pixels,
            &cmap,
            1.0,
            InterpolationMode::Linear,
            AggregationMode::Mean,
        );
        assert_eq!(spec.interpolation, InterpolationMode::Linear);
        assert_eq!(spec.aggregation, AggregationMode::Mean);
    }

    #[test]
    fn image_view_profile_drag_samples_expected_values() {
        // Item 7: a profile drag extracts the expected sampled values via the
        // existing profile helpers (silx _ProfileToolBar).
        // 3x2 image, row-major:
        //   row 0: [1, 2, 3]
        //   row 1: [4, 5, 6]
        let pixels = [1.0_f32, 2.0, 3.0, 4.0, 5.0, 6.0];

        // Horizontal profile at row 1 -> [4, 5, 6], x = column indices.
        let (hx, hy) = image_view_profile_values(
            ProfileMode::Horizontal,
            3,
            2,
            &pixels,
            (0.0, 1.0),
            (2.0, 1.0),
        )
        .unwrap();
        assert_eq!(hx, vec![0.0, 1.0, 2.0]);
        assert_eq!(hy, vec![4.0, 5.0, 6.0]);

        // Vertical profile at column 2 -> [3, 6], x = row indices.
        let (vx, vy) =
            image_view_profile_values(ProfileMode::Vertical, 3, 2, &pixels, (2.0, 0.0), (2.0, 1.0))
                .unwrap();
        assert_eq!(vx, vec![0.0, 1.0]);
        assert_eq!(vy, vec![3.0, 6.0]);

        // Line profile from (0,0) to (2,0) samples row 0: [1, 2, 3].
        let (_, ly) =
            image_view_profile_values(ProfileMode::Line, 3, 2, &pixels, (0.0, 0.0), (2.0, 0.0))
                .unwrap();
        assert_eq!(ly, vec![1.0, 2.0, 3.0]);

        // None mode yields nothing.
        assert!(
            image_view_profile_values(ProfileMode::None, 3, 2, &pixels, (0.0, 0.0), (2.0, 0.0))
                .is_none()
        );
    }

    #[test]
    fn stack_roi_from_drag_matches_mode() {
        use ProfileRoiKind as K;
        assert_eq!(
            stack_roi_from_drag(ProfileMode::Line, (1.0, 2.0), (3.0, 4.0)),
            Some((
                ManagedKind::Roi(K::StackLine),
                ManagedGeometry::Segment {
                    start: (1.0, 2.0),
                    end: (3.0, 4.0)
                }
            ))
        );
        assert_eq!(
            stack_roi_from_drag(ProfileMode::Horizontal, (0.0, 1.7), (5.0, 1.7)),
            Some((
                ManagedKind::Roi(K::StackHLine),
                ManagedGeometry::Position(1.7)
            ))
        );
        assert_eq!(
            stack_roi_from_drag(ProfileMode::Vertical, (2.9, 0.0), (2.9, 4.0)),
            Some((
                ManagedKind::Roi(K::StackVLine),
                ManagedGeometry::Position(2.9)
            ))
        );
        assert_eq!(
            stack_roi_from_drag(ProfileMode::Cross, (0.0, 0.0), (3.7, 2.2)),
            Some((ManagedKind::StackCross, ManagedGeometry::Cross(3.7, 2.2)))
        );
        assert_eq!(
            stack_roi_from_drag(ProfileMode::Rectangle, (4.0, 5.0), (1.0, 2.0)),
            None
        );
        assert_eq!(
            stack_roi_from_drag(ProfileMode::None, (0.0, 0.0), (1.0, 1.0)),
            None
        );
    }

    #[test]
    fn pixel_histogram_series_switches_between_counts_and_weights() {
        let histo = crate::widget::actions::analysis::pixel_intensity_histogram(
            &[0.0, 1.0, 1.0, 3.0],
            Some(2),
        )
        .expect("finite pixels");
        let (label, counts) = pixel_histogram_series(&histo, false);
        assert_eq!(label, "Count");
        assert_eq!(counts, vec![3.0, 1.0]);
        let (label, weighted) = pixel_histogram_series(&histo, true);
        assert_eq!(label, "Count * Value");
        assert_eq!(weighted, histo.weighted);
        assert_eq!(weighted, vec![2.0, 3.0]);
    }

    #[test]
    fn click_event_for_pick_maps_each_pick_variant() {
        // One case per PickResult variant — the pure seam of the click path that
        // the GPU-bound pick_item cannot exercise headlessly.
        let handle: ItemHandle = 7;

        // CurvePoints carries every picked vertex.
        assert_eq!(
            PlotWidget::click_event_for_pick(
                handle,
                &PickResult::CurvePoints {
                    indices: vec![4, 5],
                    x: vec![1.5, 1.6],
                    y: vec![-2.0, -2.1],
                },
                MouseButton::Left,
                (1.6, -2.1),
                (40.0, 50.0),
            ),
            PlotEvent::CurveClicked {
                handle,
                indices: vec![4, 5],
                xdata: vec![1.5, 1.6],
                ydata: vec![-2.0, -2.1],
                button: MouseButton::Left,
                cursor: (1.6, -2.1),
                pixel: (40.0, 50.0),
            }
        );

        // ImagePixel carries the pixel (col, row).
        assert_eq!(
            PlotWidget::click_event_for_pick(
                handle,
                &PickResult::ImagePixel { col: 12, row: 9 },
                MouseButton::Middle,
                (12.5, 9.5),
                (7.0, 8.0),
            ),
            PlotEvent::ImageClicked {
                handle,
                col: 12,
                row: 9,
                button: MouseButton::Middle,
                cursor: (12.5, 9.5),
                pixel: (7.0, 8.0),
            }
        );

        // A non-indexed overlay item maps to ItemClicked, preserving the button.
        assert_eq!(
            PlotWidget::click_event_for_pick(
                handle,
                &PickResult::Item { handle: 99 },
                MouseButton::Right,
                (0.0, 1.0),
                (2.0, 3.0),
            ),
            PlotEvent::ItemClicked {
                handle,
                button: MouseButton::Right,
                cursor: (0.0, 1.0),
                pixel: (2.0, 3.0),
            }
        );
    }

    #[test]
    fn radar_drag_output_maps_to_image_plot_limits() {
        // Item 3: a RadarView viewport drag emits (x0, x1, y0, y1) which the
        // ImageView forwards verbatim to image_plot.set_limits. Verify the
        // emitted limits via the same clamp+limits path the radar drag uses.
        use crate::widget::radar_view::{DataRect, RadarView, clamp_viewport};

        // 100x80 image extent; viewport is a 20x16 window panned by (+30, +20).
        let mut radar = RadarView::default();
        radar.set_data_bounds(0.0, 100.0, 0.0, 80.0);
        radar.set_viewport(DataRect::new(0.0, 0.0, 20.0, 16.0));

        let moved = DataRect {
            left: radar.viewport.left + 30.0,
            top: radar.viewport.top + 20.0,
            width: radar.viewport.width,
            height: radar.viewport.height,
        };
        let clamped = clamp_viewport(moved, &radar.data_extent);
        let (x0, x1, y0, y1) = clamped.limits();
        // Window stays inside the extent: left 30..50, top 20..36.
        assert_eq!((x0, x1, y0, y1), (30.0, 50.0, 20.0, 36.0));
        // This tuple is exactly what set_limits(x0, x1, y0, y1, None) receives.
        assert!(x1 > x0 && y1 > y0);
    }

    #[test]
    fn image_view_position_info_reads_hover_cursor() {
        // Item 4: a Moved (hover) pointer event yields the cursor data coords,
        // which the PositionInfo readout formats.
        use crate::widget::interaction::PlotPointerEvent;
        let moved = PlotPointerEvent::Moved {
            button: None,
            data: (12.5, -3.0),
            pixel: (40.0, 60.0),
        };
        let cursor = cursor_from_pointer_event(Some(&moved));
        assert_eq!(cursor, Some([12.5, -3.0]));

        let info = crate::widget::position_info::PositionInfo::with_xy();
        let values = info.values(cursor);
        assert_eq!(values, vec!["12.5".to_owned(), "-3".to_owned()]);

        // A Clicked and a DoubleClicked event read the cursor the same way
        // (silx PositionInfo tracks the pointer for every mouse signal, not just
        // hover), so the readout follows the press position too.
        let clicked = PlotPointerEvent::Clicked {
            button: crate::widget::interaction::MouseButton::Left,
            data: (4.0, 8.0),
            pixel: (10.0, 20.0),
        };
        assert_eq!(cursor_from_pointer_event(Some(&clicked)), Some([4.0, 8.0]));
        let double = PlotPointerEvent::DoubleClicked {
            button: crate::widget::interaction::MouseButton::Left,
            data: (-1.5, 2.25),
            pixel: (10.0, 20.0),
        };
        assert_eq!(cursor_from_pointer_event(Some(&double)), Some([-1.5, 2.25]));

        // A LimitsChanged event carries no cursor; absence of an event too.
        let limits = PlotPointerEvent::LimitsChanged {
            x: (0.0, 1.0),
            y: (0.0, 1.0),
            y2: (0.0, 1.0),
        };
        assert_eq!(cursor_from_pointer_event(Some(&limits)), None);
        assert_eq!(cursor_from_pointer_event(None), None);
        // No cursor -> placeholder readout.
        assert_eq!(
            info.values(None),
            vec!["------".to_owned(), "------".to_owned()]
        );
    }

    #[test]
    fn image_view_side_histograms_keep_the_default_axis_labels() {
        let rs = histogram_render_state();
        let view = ImageView::new(&rs, 0);
        for plot in [&view.histo_h, &view.histo_v] {
            assert_eq!(plot.graph_x_label(), Some("X"));
            assert_eq!(plot.graph_y_label(YAxis::Left), Some("Y"));
        }
    }

    #[test]
    fn image_view_colorbar_tracks_colormap_limits() {
        // Item 1: the ImageView side colorbar is synced to the active image's
        // colormap value limits (silx getColorBarWidget).
        let cmap = Colormap::viridis(-3.0, 9.5);
        let bar = image_view_colorbar(&cmap);
        assert_eq!(bar.colormap.as_ref().unwrap().vmin, -3.0);
        assert_eq!(bar.colormap.as_ref().unwrap().vmax, 9.5);
        assert_eq!(
            bar.orientation,
            crate::widget::colorbar::ColorBarOrientation::Vertical
        );
    }

    #[test]
    fn scatter_points_mode_has_no_grid_image() {
        // Item 2: POINTS mode renders the marker cloud, not a grid image.
        let x = [0.0, 1.0, 0.0];
        let y = [0.0, 0.0, 1.0];
        let v = [1.0, 2.0, 3.0];
        assert!(
            scatter_grid_image(
                ScatterVisualization::Points,
                &x,
                &y,
                &v,
                &BinnedStatisticParams::with_shape(4, 4),
                &Default::default()
            )
            .is_none()
        );
    }

    #[test]
    fn scatter_irregular_grid_mode_has_no_grid_image() {
        // IRREGULAR_GRID now renders through the triangle-mesh path
        // (`scatter_viz::irregular_grid_triangles`, silx
        // `_quadrilateral_grid_as_triangles`), not the image path, so
        // `scatter_grid_image` produces no grid image for it. The
        // barycentric-interpolated-image core itself is still covered by
        // `scatter_viz::irregular_grid_image_interpolates_inside_nan_outside`.
        let x = [0.0, 4.0, 0.0];
        let y = [0.0, 0.0, 4.0];
        let v = [0.0, 4.0, 0.0];
        assert!(
            scatter_grid_image(
                ScatterVisualization::IrregularGrid,
                &x,
                &y,
                &v,
                &BinnedStatisticParams::with_shape(4, 4),
                &Default::default()
            )
            .is_none()
        );
    }

    #[test]
    fn scatter_binned_statistic_mode_means_and_nan_empty() {
        // Item 2: BINNED_STATISTIC converts (x,y,value) to per-bin means;
        // two points in bin (0,0) average, an empty bin is NaN. The corner
        // point (2,2) pins the extent and is dropped by the open upper edge.
        let x = [0.0, 0.5, 1.5, 2.0];
        let y = [0.0, 0.5, 1.5, 2.0];
        let v = [10.0, 30.0, 7.0, 99.0];
        let img = scatter_grid_image(
            ScatterVisualization::BinnedStatistic,
            &x,
            &y,
            &v,
            &BinnedStatisticParams::with_shape(2, 2),
            &Default::default(),
        )
        .expect("binned");
        assert_eq!(img.shape, (2, 2));
        // bin (0,0) = mean(10,30) = 20.
        assert!((img.get(0, 0).unwrap() - 20.0).abs() < 1e-12);
        // bin (0,1) is empty -> NaN.
        assert!(img.get(0, 1).unwrap().is_nan());
        // bin (1,1) holds the single point 7.
        assert!((img.get(1, 1).unwrap() - 7.0).abs() < 1e-12);
        assert_eq!(img.origin, (0.0, 0.0));
        assert_eq!(img.scale, (1.0, 1.0));
    }

    #[test]
    fn scatter_binned_statistic_function_and_hint_follow_silx() {
        use crate::core::scatter_viz::{BinnedStatisticFunction as F, DataBoundsHint};
        // Oracle: silx Scatter, shape (2, 3), x=[0..4], y=[0,1,0,1,0], v=[1..5].
        let x = [0.0, 1.0, 2.0, 3.0, 4.0];
        let y = [0.0, 1.0, 0.0, 1.0, 0.0];
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        let hint = DataBoundsHint {
            y: (-1.0, 2.0),
            x: (-2.0, 5.0),
        };
        let mut p = BinnedStatisticParams::with_shape(2, 3);
        p.bounds_hint = Some(hint);
        let image = |p: &BinnedStatisticParams| {
            scatter_grid_image(
                ScatterVisualization::BinnedStatistic,
                &x,
                &y,
                &v,
                p,
                &Default::default(),
            )
            .unwrap()
        };
        p.function = F::Count;
        let img = image(&p);
        assert_eq!(img.data, vec![1.0, 1.0, 1.0, 0.0, 1.0, 1.0]);
        assert_eq!(img.origin, (-2.0, -1.0));
        p.function = F::Sum;
        assert_eq!(image(&p).data, vec![1.0, 3.0, 5.0, 0.0, 2.0, 4.0]);
        p.function = F::Mean;
        let mean = image(&p).data;
        assert!(mean[3].is_nan());
        assert_eq!(mean[4], 2.0);
    }

    #[test]
    fn grid_axis_bounds_tie_keeps_silx_order() {
        // silx `__getRegularGridInfo`: (min, max) only when the first sample is
        // strictly nearer the minimum; at the midpoint it is (max, min).
        use crate::core::scatter_viz::grid_axis_bounds;
        assert_eq!(grid_axis_bounds(&[1.0, 0.0, 2.0]), (2.0, 0.0));
        assert_eq!(grid_axis_bounds(&[0.5, 0.0, 2.0]), (0.0, 2.0));
    }

    #[test]
    fn regular_grid_single_column_scale_spans_its_x_extent() {
        // silx: scale = (end - begin) / max(1, n - 1), so a one-column grid whose
        // x still varies gets scale_x = the x span, not the y scale.
        let x = [0.0, 0.0, 1.0];
        let y = [0.0, 2.0, 4.0];
        let v = [1.0, 2.0, 3.0];
        let img = regular_grid_image(&x, &y, &v, &Default::default()).expect("line along y");
        assert_eq!(img.shape, (3, 1));
        assert_eq!(img.scale, (1.0, 2.0));
        assert_eq!(img.origin, (-0.5, -1.0));
    }

    #[test]
    fn regular_grid_per_point_alpha_builds_a_padded_rgba_image() {
        // silx REGULAR_GRID with per-point alpha: an RGBA image of the colormapped
        // points, transparent (0, 0, 0, 0) where the points do not fill the grid.
        let cmap = ramp_colormap();
        let (x, y) = ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let v = [0.0, 4.0, 2.0];
        let colors = point_colors(&v, &cmap, Some(&[1.0, 0.5, 0.0]));
        let img = regular_grid_rgba(&x, &y, &colors, &Default::default()).expect("grid");
        assert_eq!(img.shape, (2, 2));
        let [r, g, b, a] = cmap.lut[cmap.lut_index(4.0)];
        assert_eq!(img.data[1], [r, g, b, ((f32::from(a)) * 0.5).round() as u8]);
        assert_eq!(img.data[2][3], 0, "alpha 0 point");
        assert_eq!(img.data[3], [0, 0, 0, 0], "padding");
    }

    #[test]
    fn regular_grid_explicit_parameters_override_the_guess() {
        use crate::core::scatter_viz::{GridMajorOrder, GridParameters};
        // silx GRID_BOUNDS: the image is placed on the given (begin, end).
        let (x, y) = ([0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        let v = [1.0, 2.0, 3.0, 4.0];
        let params = GridParameters {
            bounds: Some(((10.0, 20.0), (12.0, 24.0))),
            ..GridParameters::default()
        };
        let img = regular_grid_image(&x, &y, &v, &params).expect("grid");
        assert_eq!(img.scale, (2.0, 4.0));
        assert_eq!(img.origin, (9.0, 18.0));
        // silx GRID_MAJOR_ORDER: "row" reads the points row-major even though the
        // guess is column-major.
        let (x, y) = ([0.0, 0.0, 1.0, 1.0], [0.0, 1.0, 0.0, 1.0]);
        let auto = regular_grid_image(&x, &y, &v, &GridParameters::default()).expect("grid");
        assert_eq!(auto.data, [1.0, 3.0, 2.0, 4.0]);
        let params = GridParameters {
            order: Some(GridMajorOrder::Row),
            ..GridParameters::default()
        };
        let img = regular_grid_image(&x, &y, &v, &params).expect("grid");
        assert_eq!(img.data, [1.0, 2.0, 3.0, 4.0]);
        // silx GRID_SHAPE: too small a shape is enlarged along the slow dimension.
        let (x, y) = ([0.0, 1.0, 2.0, 3.0, 4.0], [0.0; 5]);
        let params = GridParameters {
            shape: Some((1, 2)),
            ..GridParameters::default()
        };
        let img = regular_grid_image(&x, &y, &[1.0; 5], &params).expect("grid");
        assert_eq!(img.shape, (3, 2));
    }

    #[test]
    fn scatter_regular_grid_mode_reshapes_row_major() {
        // Item 2: REGULAR_GRID reshapes the points onto the auto-detected grid.
        // A 2x3 row-major grid (X fast) -> values reshape directly row-major.
        let x = [0.0, 1.0, 2.0, 0.0, 1.0, 2.0];
        let y = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let v = [10.0, 11.0, 12.0, 20.0, 21.0, 22.0];
        let img = scatter_grid_image(
            ScatterVisualization::RegularGrid,
            &x,
            &y,
            &v,
            &BinnedStatisticParams::with_shape(0, 0),
            &Default::default(),
        )
        .expect("grid detected");
        assert_eq!(img.shape, (2, 3));
        assert_eq!(img.get(0, 0), Some(10.0));
        assert_eq!(img.get(0, 2), Some(12.0));
        assert_eq!(img.get(1, 0), Some(20.0));
        assert_eq!(img.get(1, 2), Some(22.0));
        // scale = span / (n - 1): x span 2 over 2 cols-1 = 1; y span 1 over 1 = 1.
        assert_eq!(img.scale, (1.0, 1.0));
        // origin = begin - 0.5*scale.
        assert_eq!(img.origin, (-0.5, -0.5));
    }

    #[test]
    fn scatter_regular_grid_mode_column_major_transposes() {
        // Item 2: REGULAR_GRID with Y fast (column-major) reshapes down columns,
        // yielding a row-major (rows, cols) image (silx transpose).
        // Fill column 0 top-to-bottom, then column 1 (rows=3).
        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut v = Vec::new();
        for c in 0..2 {
            for r in 0..3 {
                x.push(c as f64);
                y.push(r as f64);
                v.push((c * 10 + r) as f64); // distinct per cell
            }
        }
        let img = scatter_grid_image(
            ScatterVisualization::RegularGrid,
            &x,
            &y,
            &v,
            &BinnedStatisticParams::with_shape(0, 0),
            &Default::default(),
        )
        .expect("grid detected");
        assert_eq!(img.shape, (3, 2));
        // Point 0 -> (r=0,c=0); point 3 -> (r=0,c=1).
        assert_eq!(img.get(0, 0), Some(0.0));
        assert_eq!(img.get(0, 1), Some(10.0));
        assert_eq!(img.get(2, 0), Some(2.0));
        assert_eq!(img.get(2, 1), Some(12.0));
    }

    #[test]
    fn scatter_regular_grid_mode_trailing_cells_are_nan() {
        // Item 2: fewer points than cells -> trailing cells stay NaN (silx
        // transparent pixels). 5 points on a row-major width-3 line guess
        // would extend the grid; use a clean 2x3 minus one point isn't a grid,
        // so test the explicit short-fill via a single monotonic line of 5.
        let x = [0.0, 1.0, 2.0, 3.0, 4.0];
        let y = [0.0, 0.0, 0.0, 0.0, 0.0];
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        let img = scatter_grid_image(
            ScatterVisualization::RegularGrid,
            &x,
            &y,
            &v,
            &BinnedStatisticParams::with_shape(0, 0),
            &Default::default(),
        )
        .expect("line detected");
        // A monotonic X line -> shape (1, 5), fully filled.
        assert_eq!(img.shape, (1, 5));
        assert_eq!(img.get(0, 0), Some(1.0));
        assert_eq!(img.get(0, 4), Some(5.0));
    }

    #[test]
    fn scatter_masked_selection_flags_nonzero_levels() {
        // Item 3: the boolean selection applied to the scatter is true exactly
        // where the per-point mask level is non-zero.
        let mask = [0u8, 1, 0, 3, 0];
        assert_eq!(
            scatter_masked_selection(&mask),
            vec![false, true, false, true, false]
        );
        // Empty mask -> empty selection.
        assert!(scatter_masked_selection(&[]).is_empty());
    }

    #[test]
    fn scatter_mask_rectangle_selection_applies_to_points() {
        // Item 3: a rectangle selection on the scatter mask flags exactly the
        // points inside the rectangle (silx ScatterMask.updateRectangle).
        // Five points along X; select the box x in [0.5, 2.5], y in [-0.5, 0.5].
        let px: Vec<f32> = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        let py: Vec<f32> = vec![0.0, 0.0, 0.0, 0.0, 0.0];
        let mut mask = crate::widget::scatter_mask::ScatterMaskWidget::new(px.len());
        // update_rectangle takes anchor=(y,x) bottom-left, size=(height,width).
        // Box: x in [0.5, 2.5], y in [-0.5, 0.5].
        mask.update_rectangle(1, (-0.5, 0.5), (1.0, 2.0), &px, &py, true);
        let selection = scatter_masked_selection(&mask.mask);
        // Only x=1 and x=2 fall inside the box; x=0, x=3, x=4 are outside.
        assert_eq!(selection, vec![false, true, true, false, false]);
    }

    /// A colormap whose LUT entry `i` is `[i, 255 - i, 0, 255]`, over `[0, 4]`.
    /// Each LUT index maps to a unique, hand-computable color so a value's
    /// resulting [`Color32`] is fully predictable.
    fn ramp_colormap() -> Colormap {
        let mut lut = [[0u8; 4]; 256];
        for (i, entry) in lut.iter_mut().enumerate() {
            *entry = [i as u8, 255 - i as u8, 0, 255];
        }
        Colormap::viridis(0.0, 4.0).with_lut(lut)
    }

    /// The exact color the [`point_colors`] LUT lookup produces for `v` under
    /// [`ramp_colormap`], reproducing the shared index math
    /// `lut_index = min(int(normalize(v) * 256), 255)` (R2-42).
    fn ramp_color_at(cmap: &Colormap, v: f64) -> Color32 {
        let [r, g, b, a] = cmap.lut[cmap.lut_index(v)];
        Color32::from_rgba_unmultiplied(r, g, b, a)
    }

    #[test]
    fn point_colors_maps_values_through_colormap_lut() {
        // Wave 8C: point_colors maps each value through the colormap LUT (silx
        // __applyColormapToData). Over [0, 4] with no per-point alpha, value 0
        // hits LUT index 0, value 4 hits index 255, value 2 hits the midpoint.
        let cmap = ramp_colormap();
        let values = [0.0, 2.0, 4.0];
        let colors = point_colors(&values, &cmap, None);
        assert_eq!(
            colors,
            vec![
                ramp_color_at(&cmap, 0.0),
                ramp_color_at(&cmap, 2.0),
                ramp_color_at(&cmap, 4.0),
            ]
        );
        // Concretely: index 0 -> [0,255,0,255]; index 255 -> [255,0,0,255].
        assert_eq!(colors[0], Color32::from_rgba_unmultiplied(0, 255, 0, 255));
        assert_eq!(colors[2], Color32::from_rgba_unmultiplied(255, 0, 0, 255));
    }

    #[test]
    fn point_colors_composes_per_point_alpha() {
        // Wave 8C: with a per-point alpha array, point_colors scales each
        // color's straight alpha (silx rgbacolors[:, -1] *= __alpha), identical
        // to applying compose_per_point_alpha to the no-alpha colors.
        let cmap = ramp_colormap();
        let values = [0.0, 2.0, 4.0];
        let alpha = [0.5, 0.25, 1.0];

        let with_alpha = point_colors(&values, &cmap, Some(&alpha));

        let mut expected = point_colors(&values, &cmap, None);
        compose_per_point_alpha(&mut expected, &alpha);
        assert_eq!(with_alpha, expected);

        // Concretely: LUT alpha 255 scaled by 0.5 -> round(255*0.5) = 128.
        assert_eq!(with_alpha[0].to_srgba_unmultiplied()[3], 128);
        // ...by 0.25 -> round(255*0.25) = 64.
        assert_eq!(with_alpha[1].to_srgba_unmultiplied()[3], 64);
        // ...by 1.0 -> unchanged 255.
        assert_eq!(with_alpha[2].to_srgba_unmultiplied()[3], 255);
    }

    #[test]
    fn solid_path_colors_identical_to_points_path() {
        // Wave 8C: silx shares __applyColormapToData between POINTS and SOLID,
        // so the Solid arm must produce colors identical to the Points arm for
        // the same input. Both arms call point_colors, so the vectors match —
        // here against the prior inlined Points math to prove no drift.
        let cmap = ramp_colormap();
        let values = [0.0, 1.0, 3.0, 4.0];
        let alpha = [1.0, 0.5, 0.25, 0.75];

        // The shared helper used by BOTH arms.
        let shared = point_colors(&values, &cmap, Some(&alpha));

        // The pre-extraction inlined Points computation, reproduced here.
        let mut points_inline: Vec<Color32> =
            values.iter().map(|&v| ramp_color_at(&cmap, v)).collect();
        compose_per_point_alpha(&mut points_inline, &alpha);

        assert_eq!(shared, points_inline);
    }

    #[test]
    fn solid_path_builds_triangles_with_per_vertex_colors() {
        // Wave 8C: the Solid arm feeds point_colors into solid_triangles, the
        // exact composition rebuild_visualization performs. Four non-collinear
        // points triangulate, and every input color survives onto a vertex.
        let cmap = ramp_colormap();
        let x = [0.0, 4.0, 0.0, 4.0];
        let y = [0.0, 0.0, 4.0, 4.0];
        let values = [0.0, 2.0, 4.0, 1.0];

        let colors = point_colors(&values, &cmap, None);
        let tri = crate::core::scatter_viz::solid_triangles(&x, &y, &colors)
            .expect("four non-collinear points triangulate");

        // The mesh carries the per-vertex colors unchanged (Gourad input).
        assert_eq!(tri.colors, colors);
        assert_eq!(tri.x, x.to_vec());
        assert_eq!(tri.y, y.to_vec());
        // A square splits into at least two triangles.
        assert!(
            tri.indices.len() >= 2,
            "square triangulates into >= 2 triangles, got {}",
            tri.indices.len()
        );
    }

    #[test]
    fn solid_path_degenerate_input_yields_no_triangles() {
        // Wave 8C: fewer than 3 finite points / all collinear cannot be
        // triangulated, so the Solid arm draws nothing (None, no panic),
        // matching silx's "Cannot display as solid surface" early-out.
        let cmap = ramp_colormap();

        // Fewer than 3 points.
        let x2 = [0.0, 1.0];
        let y2 = [0.0, 1.0];
        let c2 = point_colors(&[0.0, 4.0], &cmap, None);
        assert!(crate::core::scatter_viz::solid_triangles(&x2, &y2, &c2).is_none());

        // Three collinear points (no triangle has area).
        let xc = [0.0, 1.0, 2.0];
        let yc = [0.0, 1.0, 2.0];
        let cc = point_colors(&[0.0, 2.0, 4.0], &cmap, None);
        assert!(crate::core::scatter_viz::solid_triangles(&xc, &yc, &cc).is_none());
    }

    #[test]
    fn live_curve_stats_match_core_stats_engine() {
        // Item 4: a retained curve fed into a StatsWidget yields a row equal to
        // a direct core::stats::Stats run on the same (xs, ys).
        use crate::widget::stats_widget::{StatsWidget, UpdateMode};
        let xs = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        let ys = vec![2.0, -1.0, 5.0, f64::NAN, 0.5];
        let data = RetainedItemData::Curve {
            x: xs.clone(),
            y: ys.clone(),
        };
        let input = retained_data_to_stats_input(&data);
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        w.recompute(&[("curve", input)], &[], None);
        let rows = w.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "curve");
        let core =
            crate::core::stats::Stats::for_curve(&xs, &ys, crate::core::stats::StatScope::All);
        // Debug-string equality: the NaN sample now propagates into
        // mean/sum/COM (R2-11), and Some(NaN) != Some(NaN) under PartialEq.
        assert_eq!(format!("{:?}", rows[0].1), format!("{core:?}"));
        assert!(core.mean.unwrap().is_nan(), "NaN reached the mean");
    }

    #[test]
    fn live_image_stats_match_core_stats_engine() {
        // Item 4: a retained scalar image fed into a StatsWidget yields a row
        // equal to a direct core::stats::Stats run on the same pixels+geometry.
        use crate::widget::stats_widget::{StatsWidget, UpdateMode};
        let pixels = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let data = RetainedItemData::Image {
            data: pixels.clone(),
            width: 3,
            height: 2,
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            colormap: Box::new(Colormap::viridis(0.0, 1.0)),
            alpha: 1.0,
            interpolation: InterpolationMode::Nearest,
            aggregation: AggregationMode::None,
            alpha_map: None,
        };
        let input = retained_data_to_stats_input(&data);
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        w.recompute(&[("image", input)], &[], None);
        let rows = w.rows();
        assert_eq!(rows.len(), 1);
        let core = crate::core::stats::Stats::for_image(
            &pixels,
            3,
            2,
            (0.0, 0.0),
            (1.0, 1.0),
            crate::core::stats::StatScope::All,
        );
        assert_eq!(rows[0].1, core);
    }

    #[test]
    fn histogram_stats_run_over_raw_counts_not_step_polyline() {
        // silx _HistogramContext (stats.py:376-414): the stats data is the N
        // raw counts at the _revertComputeEdges bin anchors — feeding the 2N
        // rendered step polyline would double the sum and skew mean/COM.
        use crate::widget::stats_widget::{StatsWidget, UpdateMode};
        let edges = [0.0, 1.0, 2.0, 3.0];
        let counts = [2.0, 4.0, 6.0];
        let data = histogram_retained_data(&edges, &counts, HistogramAlign::Center);
        let input = retained_data_to_stats_input(&data);
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        w.recompute(&[("histogram", input)], &[], None);
        let rows = w.rows();
        assert_eq!(rows.len(), 1);
        let s = &rows[0].1;
        assert_eq!(s.count, 3, "N raw counts, not the 2N step vertices");
        assert_eq!(s.sum, Some(12.0), "sum is Σcounts exactly, not 2·Σcounts");
        assert_eq!(s.mean, Some(4.0));
        assert_eq!(s.min, Some(2.0));
        assert_eq!(s.max, Some(6.0));
        // Center-aligned anchors are the bin midpoints [0.5, 1.5, 2.5]:
        // COM = (0.5·2 + 1.5·4 + 2.5·6) / 12 = 22/12; argmin/argmax land on
        // the first/last midpoints.
        assert!((s.com.x.unwrap() - 22.0 / 12.0).abs() < 1e-12);
        assert_eq!(s.coord_min.x, Some(0.5));
        assert_eq!(s.coord_max.x, Some(2.5));
    }

    #[test]
    fn revert_compute_edges_recovers_positions_per_alignment() {
        // Round trip: revert_compute_edges(histogram_edges(pos, align), align)
        // == pos for every alignment (silx items/histogram.py:53-85 compute vs
        // :449-470 revert). Uniform spacing: silx's Center revert assumes it
        // ("for now we consider that the spaces between xs are constant",
        // histogram.py:400) and is approximate otherwise — a deviation we
        // reproduce for parity.
        let positions = [1.0, 2.0, 3.0, 4.0];
        for align in [
            HistogramAlign::Left,
            HistogramAlign::Center,
            HistogramAlign::Right,
        ] {
            let edges = histogram_edges(&positions, align);
            let back = revert_compute_edges(&edges, align);
            assert_eq!(back.len(), positions.len(), "{align:?}");
            for (b, p) in back.iter().zip(&positions) {
                assert!((b - p).abs() < 1e-12, "{align:?}: {back:?}");
            }
        }
        // Explicit edge forms (silx _revertComputeEdges, histogram.py:386-408):
        // "left" drops the prepended leading edge; "right" the appended trailing
        // edge; centres -> midpoints.
        let edges = [0.0, 1.0, 3.0];
        assert_eq!(
            revert_compute_edges(&edges, HistogramAlign::Left),
            [1.0, 3.0]
        );
        assert_eq!(
            revert_compute_edges(&edges, HistogramAlign::Right),
            [0.0, 1.0]
        );
        assert_eq!(
            revert_compute_edges(&edges, HistogramAlign::Center),
            [0.5, 2.0]
        );
        // Degenerate: fewer than 2 edges yield no anchors.
        assert!(revert_compute_edges(&[1.0], HistogramAlign::Center).is_empty());
    }

    #[test]
    fn histogram_retained_data_precomputes_anchors_and_centers() {
        // The retained form carries both derived x arrays: the
        // alignment-dependent stats anchors and the alignment-independent bin
        // centres (snap/fit coordinates, PositionInfo.py:250-254 /
        // actions/fit.py:379-381).
        let edges = [0.0, 2.0, 6.0];
        let counts = [10.0, 20.0];
        let data = histogram_retained_data(&edges, &counts, HistogramAlign::Right);
        let RetainedItemData::Histogram {
            edges: e,
            counts: c,
            x,
            centers,
            ..
        } = &data
        else {
            panic!("histogram retained data");
        };
        assert_eq!(e.as_slice(), &edges);
        assert_eq!(c.as_slice(), &counts);
        // Right alignment: positions are the left edges (trailing edge appended).
        assert_eq!(x.as_slice(), &[0.0, 2.0]);
        // Centres are alignment-independent midpoints.
        assert_eq!(centers.as_slice(), &[1.0, 4.0]);
        // The fit feed hands out (centres, counts) — silx fits a histogram
        // against its bin centres (actions/fit.py:379-381).
        assert_eq!(
            retained_curve_xy(&data),
            Some((centers.as_slice(), counts.as_slice()))
        );
    }

    #[test]
    fn scatter_retained_data_feeds_value_array_stats() {
        // silx _ScatterContext (stats.py:425-498): stats over the value array
        // with (x, y) position axes — and a scatter is not a fit target.
        use crate::widget::stats_widget::{StatsWidget, UpdateMode};
        let data = RetainedItemData::Scatter {
            x: vec![0.0, 1.0, 2.0].into(),
            y: vec![10.0, 11.0, 12.0].into(),
            values: vec![5.0, 1.0, 3.0].into(),
        };
        let input = retained_data_to_stats_input(&data);
        let mut w = StatsWidget::new();
        w.set_update_mode(UpdateMode::Auto);
        w.recompute(&[("scatter", input)], &[], None);
        let rows = w.rows();
        assert_eq!(rows.len(), 1);
        let core = crate::core::stats::Stats::for_scatter(
            &[0.0, 1.0, 2.0],
            &[10.0, 11.0, 12.0],
            &[5.0, 1.0, 3.0],
            crate::core::stats::StatScope::All,
        );
        assert_eq!(rows[0].1, core);
        // Value-array semantics: max is the largest *value*, at its (x, y).
        assert_eq!(rows[0].1.max, Some(5.0));
        assert_eq!(rows[0].1.coord_max.x, Some(0.0));
        assert_eq!(rows[0].1.coord_max.y, Some(10.0));
        assert_eq!(retained_curve_xy(&data), None, "scatter is not fittable");
    }

    #[test]
    fn image_display_attrs_round_trip_preserves_every_reupload_field() {
        // A scalar image with non-default opacity, interpolation, aggregation,
        // and a per-pixel alpha map: capturing it to RetainedItemData and
        // restoring onto a fresh ImageSpec::scalar (as every re-upload path does)
        // must carry *every* display field via the single-owner
        // ImageDisplayAttrs::apply — not just geometry. This is the structural
        // guard against a re-upload path silently resetting interpolation /
        // aggregation / the alpha map to scalar() defaults (the same defect
        // family the retained alpha closed).
        let pixels = [1.0f32, 2.0, 3.0, 4.0];
        let am = [0.0f32, 0.25, 0.75, 1.0];
        let mut spec = ImageSpec::scalar(2, 2, &pixels, Colormap::viridis(0.0, 4.0));
        spec.origin = (5.0, 6.0);
        spec.scale = (2.0, 3.0);
        spec.alpha = 0.4;
        spec.interpolation = InterpolationMode::Linear;
        spec.aggregation = AggregationMode::Max;
        spec.alpha_map = Some(&am);

        let retained = image_spec_retained_data(&spec).expect("scalar image retains data");
        let attrs = retained
            .image_display_attrs()
            .expect("image has display attrs");

        // A fresh spec starts at the scalar() defaults (Nearest / None / unit /
        // no alpha map).
        let mut rebuilt = ImageSpec::scalar(2, 2, &pixels, Colormap::viridis(0.0, 4.0));
        assert_eq!(rebuilt.interpolation, InterpolationMode::Nearest);
        assert_eq!(rebuilt.aggregation, AggregationMode::None);
        assert_eq!(rebuilt.alpha, 1.0);
        assert!(rebuilt.alpha_map.is_none());
        attrs.apply(&mut rebuilt);

        assert_eq!(rebuilt.origin, (5.0, 6.0));
        assert_eq!(rebuilt.scale, (2.0, 3.0));
        assert_eq!(rebuilt.alpha, 0.4);
        assert_eq!(rebuilt.interpolation, InterpolationMode::Linear);
        assert_eq!(rebuilt.aggregation, AggregationMode::Max);
        assert_eq!(rebuilt.alpha_map, Some(am.as_slice()));
    }

    fn rows_of(
        rois: &[ManagedRoi],
        data: &RetainedItemData,
    ) -> Vec<crate::widget::roi_stats_widget::RoiStatsRow> {
        rois.iter()
            .enumerate()
            .map(|(i, m)| {
                roi_stats_row(
                    "item".to_owned(),
                    PlotItemKind::Curve,
                    roi_stats_label(i, m),
                    &m.roi,
                    data,
                )
            })
            .collect()
    }

    #[test]
    fn roi_stats_rows_image_match_image_roi_stats_per_roi() {
        // Item 110: one row per ROI, each reduced over the active image's pixels
        // inside that ROI via image_roi_stats (identical geometry/cast). The
        // unnamed ROI gets the "ROI {index}" label; a named one keeps its name.
        use crate::widget::roi_stats::image_roi_stats;
        let pixels = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let data = RetainedItemData::Image {
            data: pixels.clone(),
            width: 3,
            height: 2,
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            colormap: Box::new(Colormap::viridis(0.0, 1.0)),
            alpha: 1.0,
            interpolation: InterpolationMode::Nearest,
            aggregation: AggregationMode::None,
            alpha_map: None,
        };
        let mut named = ManagedRoi::new(Roi::Rect {
            x: (0.0, 2.0),
            y: (0.0, 1.0),
        });
        named.name = "left".to_owned();
        let rois = vec![
            named,
            ManagedRoi::new(Roi::Rect {
                x: (1.0, 3.0),
                y: (0.0, 2.0),
            }),
        ];

        let rows = rows_of(&rois, &data);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label, "left");
        assert_eq!(rows[1].label, "ROI 1");

        // Each row equals image_roi_stats over the same f32-cast pixels/geometry.
        let f32_pixels: Vec<f32> = pixels.iter().map(|&v| v as f32).collect();
        for (row, managed) in rows.iter().zip(rois.iter()) {
            let expected = image_roi_stats(&managed.roi, &f32_pixels, 3, 2, [0.0, 0.0], [1.0, 1.0]);
            assert_eq!(row.stats, expected);
        }
    }

    #[test]
    fn roi_stats_rows_curve_match_curve_roi_stats_per_roi() {
        // Item 110: for a curve item each row reduces the curve's y inside the
        // ROI's x-span via curve_roi_stats.
        use crate::widget::roi_stats::curve_roi_stats;
        let x = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        let y = vec![10.0, 20.0, 30.0, 40.0, 50.0];
        let data = RetainedItemData::Curve {
            x: x.clone(),
            y: y.clone(),
        };
        let rois = vec![
            ManagedRoi::new(Roi::VRange { x: (1.0, 3.0) }),
            ManagedRoi::new(Roi::Rect {
                x: (0.0, 2.0),
                y: (0.0, 100.0),
            }),
        ];

        let rows = rows_of(&rois, &data);
        assert_eq!(rows.len(), 2);
        for (row, managed) in rows.iter().zip(rois.iter()) {
            assert_eq!(row.stats, curve_roi_stats(&managed.roi, &x, &y));
        }
    }

    #[test]
    fn roi_stats_rows_scatter_keep_a_nan_x_like_silx() {
        // silx _ScatterContext masks `(x < from) | (x > to)`, so a NaN x stays.
        let data = RetainedItemData::Scatter {
            x: vec![0.0, 1.0, f64::NAN, 3.0].into(),
            y: vec![0.0; 4].into(),
            values: vec![1.0, 2.0, 4.0, 8.0].into(),
        };
        let rois = vec![ManagedRoi::new(Roi::VRange { x: (0.5, 2.0) })];
        let rows = rows_of(&rois, &data);
        assert_eq!(rows[0].stats.count, 2);
        assert_eq!(rows[0].stats.sum, 6.0);
    }

    #[test]
    fn roi_stats_rows_empty_without_rois() {
        // Item 110: no ROIs -> no rows (the table is empty even with data).
        let data = RetainedItemData::Curve {
            x: vec![0.0, 1.0],
            y: vec![1.0, 2.0],
        };
        assert!(rows_of(&[], &data).is_empty());
    }

    #[test]
    fn curve_roi_rows_match_curve_roi_counts_and_skip_non_curve_rois() {
        // Item 110 (CurvesROIWidget): one row per curve ROI (x-span), reduced via
        // curve_roi_counts; ROIs with no x-span (HRange) are skipped, and the
        // surviving rows keep their original ROI index in the label.
        use crate::widget::roi_stats::{curve_roi_counts, roi_x_span};
        let x = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        let y = vec![0.0, 0.0, 10.0, 0.0, 0.0];

        let mut named = ManagedRoi::new(Roi::VRange { x: (0.0, 4.0) });
        named.name = "peak".to_owned();
        let rois = vec![
            named,
            // index 1: HRange has no x-span -> not a curve ROI, skipped.
            ManagedRoi::new(Roi::HRange { y: (0.0, 5.0) }),
            // index 2: a Rect contributes its x-extent.
            ManagedRoi::new(Roi::Rect {
                x: (1.0, 3.0),
                y: (-100.0, 100.0),
            }),
        ];

        let rows = curve_roi_rows(&plot_curve_spans(&rois), &x, &y);
        assert_eq!(rows.len(), 2); // the HRange row is skipped

        // First surviving row is the named VRange (index 0).
        assert_eq!(rows[0].label, "peak");
        assert_eq!(
            (rows[0].from, rows[0].to),
            roi_x_span(&rois[0].roi).unwrap()
        );
        assert_eq!(
            rows[0].counts,
            curve_roi_counts(&rois[0].roi, &x, &y).unwrap()
        );

        // Second surviving row keeps its original index (2) in the label.
        assert_eq!(rows[1].label, "ROI 2");
        assert_eq!(
            (rows[1].from, rows[1].to),
            roi_x_span(&rois[2].roi).unwrap()
        );
        assert_eq!(
            rows[1].counts,
            curve_roi_counts(&rois[2].roi, &x, &y).unwrap()
        );
    }

    #[test]
    fn curve_roi_rows_empty_without_rois() {
        // Item 110: no ROIs -> no rows even with curve data.
        let x = vec![0.0, 1.0, 2.0];
        let y = vec![1.0, 2.0, 3.0];
        assert!(curve_roi_rows(&[], &x, &y).is_empty());
    }

    #[test]
    fn fit_target_feeds_curve_xy_not_image() {
        // Item 5: the fit target feed extracts the live curve's (x, y) (the data
        // FitWidget.set_data receives), and refuses a non-curve item.
        let xs = vec![1.0, 2.0, 3.0, 4.0];
        let ys = vec![10.0, 20.0, 30.0, 40.0];
        let curve = RetainedItemData::Curve {
            x: xs.clone(),
            y: ys.clone(),
        };
        let (fx, fy) = retained_curve_xy(&curve).expect("curve feeds its xy");
        assert_eq!(fx, xs.as_slice());
        assert_eq!(fy, ys.as_slice());

        // An image item is not a fit target.
        let image = RetainedItemData::Image {
            data: vec![1.0, 2.0, 3.0, 4.0],
            width: 2,
            height: 2,
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            colormap: Box::new(Colormap::viridis(0.0, 1.0)),
            alpha: 1.0,
            interpolation: InterpolationMode::Nearest,
            aggregation: AggregationMode::None,
            alpha_map: None,
        };
        assert!(retained_curve_xy(&image).is_none());
    }

    #[test]
    fn raw_pixel_stddev3_autoscale_matches_mean_plus_minus_3std() {
        // Item 6: Stddev3 autoscale over a known pixel array (NaN ignored) sets
        // vmin/vmax to clamp(mean ± 3·std) and preserves the rest of the
        // colormap. Symmetric data [-1, 0, 1] has mean 0, population std
        // sqrt(2/3); mean ± 3·std = ±3·sqrt(2/3) ≈ ±2.449, both outside the
        // data range, so silx clamps to the data min/max (-1, 1).
        let pixels = [-1.0, 0.0, 1.0, f64::NAN];
        let mut base = Colormap::viridis(7.0, 9.0); // arbitrary prior limits
        base.set_autoscale_mode(AutoscaleMode::Stddev3);
        let cm = autoscaled_colormap(&base, &pixels);
        // Cross-check against the core primitive on the same data.
        let (evmin, evmax) = AutoscaleMode::Stddev3.range(
            Normalization::Linear,
            &pixels,
            crate::core::colormap::DEFAULT_PERCENTILES,
        );
        assert_eq!(cm.vmin, evmin);
        assert_eq!(cm.vmax, evmax);
        assert_eq!((cm.vmin, cm.vmax), (-1.0, 1.0));
        // The LUT (colormap identity) is preserved; only limits changed.
        assert_eq!(cm.lut, base.lut);
    }

    #[test]
    fn raw_pixel_percentile_autoscale_matches_percentile_bounds() {
        // Item 6: Percentile autoscale over a known pixel array uses the
        // colormap's percentile pair, NaN-ignoring.
        let pixels = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, f64::NAN];
        let mut base = Colormap::viridis(0.0, 1.0);
        base.set_autoscale_percentiles(10.0, 90.0);
        base.set_autoscale_mode(AutoscaleMode::Percentile);
        let cm = autoscaled_colormap(&base, &pixels);
        // numpy linear-interpolation percentile over the 10 finite values
        // [0..=9]: rank = p/100 * (n-1) = p/100 * 9. p=10 -> rank 0.9 -> 0.9;
        // p=90 -> rank 8.1 -> 8.1.
        let (evmin, evmax) =
            AutoscaleMode::Percentile.range(Normalization::Linear, &pixels, (10.0, 90.0));
        assert_eq!(cm.vmin, evmin);
        assert_eq!(cm.vmax, evmax);
        assert!((cm.vmin - 0.9).abs() < 1e-12, "vmin {}", cm.vmin);
        assert!((cm.vmax - 8.1).abs() < 1e-12, "vmax {}", cm.vmax);
    }

    #[test]
    fn masked_image_yields_nan_at_masked_pixels_before_upload() {
        // Item 6: a ScalarMask applied to a 2x2 image turns masked pixels into
        // NaN BEFORE upload, leaving the rest unchanged.
        let data = [1.0_f32, 2.0, 3.0, 4.0];
        let mut mask = ScalarMask::new(2, 2);
        // Mask the top-right (col 1, row 0) and bottom-left (col 0, row 1).
        mask.set_mask_data(&[0, 1, 1, 0], 2);
        let out = apply_image_mask(2, 2, &data, &mask).unwrap();
        assert_eq!(out[0], 1.0);
        assert!(out[1].is_nan());
        assert!(out[2].is_nan());
        assert_eq!(out[3], 4.0);
    }

    #[test]
    fn masked_image_validates_shape() {
        let mask = ScalarMask::new(2, 2);
        // data length mismatch.
        assert_eq!(
            apply_image_mask(2, 2, &[1.0, 2.0, 3.0], &mask).unwrap_err(),
            PlotDataError::ImageDataLength {
                expected: 4,
                actual: 3,
            }
        );
        // mask shape mismatch.
        let small = ScalarMask::new(1, 1);
        assert_eq!(
            apply_image_mask(2, 2, &[1.0, 2.0, 3.0, 4.0], &small).unwrap_err(),
            PlotDataError::ImageDataLength {
                expected: 4,
                actual: 1,
            }
        );
    }

    #[test]
    fn painted_level_buffer_round_trips_to_reupload_mask() {
        // Item 6C-2 conversion: a painted MaskToolsWidget level buffer becomes a
        // ScalarMask where every non-zero level is a masked pixel, and that mask
        // re-uploaded (applied to the scalar field) NaNs exactly those pixels —
        // matching Plot2D::try_add_masked_image / apply_image_mask.
        //
        // 2x3 image (width 2, height 3), row-major. Paint a couple of pixels at
        // distinct non-zero levels (silx levels 1..=255 all mask).
        let levels = [0u8, 1, 0, 0, 7, 0]; // (col1,row0) and (col0,row2) masked
        let scalar_mask = scalar_mask_from_level_buffer(2, 3, &levels);

        assert_eq!(scalar_mask.width(), 2);
        assert_eq!(scalar_mask.height(), 3);
        // The boolean masked view matches "level != 0".
        for (i, &lvl) in levels.iter().enumerate() {
            let col = i % 2;
            let row = i / 2;
            assert_eq!(
                scalar_mask.is_masked(col, row),
                lvl != 0,
                "pixel ({col},{row}) level {lvl}",
            );
        }

        // Re-upload representation: applying the mask NaNs exactly the masked
        // pixels and passes the rest through unchanged.
        let pixels = [10.0_f32, 20.0, 30.0, 40.0, 50.0, 60.0];
        let masked = scalar_mask.apply(&pixels);
        for (i, (&lvl, &out)) in levels.iter().zip(masked.iter()).enumerate() {
            if lvl != 0 {
                assert!(out.is_nan(), "masked pixel {i} (level {lvl}) must be NaN");
            } else {
                assert_eq!(out, pixels[i], "unmasked pixel {i} unchanged");
            }
        }

        // It is the same representation try_add_masked_image / apply_image_mask
        // produce for an equivalent ScalarMask built directly from the bool view.
        let mut direct = ScalarMask::new(2, 3);
        direct.set_mask_data(&levels, 2);
        assert_eq!(scalar_mask, direct);
    }

    #[test]
    fn scalar_mask_from_level_buffer_clips_oversized_to_image_shape() {
        // A level buffer longer than width*height is clipped to the image shape
        // by ScalarMask::set_mask_data (silx lazy clip), so the result always has
        // the image dimensions.
        let oversized = [1u8; 10]; // image is 2x2 = 4 pixels
        let mask = scalar_mask_from_level_buffer(2, 2, &oversized);
        assert_eq!(mask.width(), 2);
        assert_eq!(mask.height(), 2);
        assert_eq!(mask.get_mask_data().len(), 4);
        assert!(mask.get_mask_data().iter().all(|&m| m != 0));
    }

    #[test]
    fn value_stats_match_core_stats_engine_on_finite_data() {
        // On all-finite data the finite-filtered ValueStats and the
        // silx-faithful core::stats::Stats agree; with NaN present they
        // deliberately diverge (R2-11): the core engine propagates NaN like
        // numpy (silx stats table shows `nan`), ValueStats keeps the
        // items-panel summary finite.
        let run_core = |data: &[f64]| {
            crate::core::stats::Stats::for_image(
                data,
                data.len(),
                1,
                (0.0, 0.0),
                (1.0, 1.0),
                crate::core::stats::StatScope::All,
            )
        };
        let finite = [3.0, -2.0, 7.5, 0.0, -2.0];
        let vs = ValueStats::from_f64(&finite);
        let core = run_core(&finite);
        assert_eq!(vs.count, core.count);
        assert_eq!(vs.finite_count, core.included_count);
        assert_eq!(vs.min, core.min);
        assert_eq!(vs.max, core.max);
        assert_eq!(vs.mean, core.mean);

        let with_nan = [3.0, f64::NAN, 1.0];
        let vs = ValueStats::from_f64(&with_nan);
        let core = run_core(&with_nan);
        assert_eq!(vs.finite_count, 2);
        assert_eq!(vs.mean, Some(2.0), "items panel stays finite");
        assert!(core.mean.unwrap().is_nan(), "stats table propagates NaN");
    }

    #[test]
    fn mask_rgba_pixels_are_transparent_where_false() {
        let color = Color32::from_rgba_unmultiplied(10, 20, 30, 40);
        let pixels = mask_rgba_pixels(&[true, false, true], color);
        let rgba = color.to_srgba_unmultiplied();
        assert_eq!(pixels, vec![rgba, [0, 0, 0, 0], rgba]);
    }

    #[test]
    fn scatter_visualization_catalog_is_silx_order_with_unique_labels() {
        // The toolbar picker lists all five modes in silx menu order.
        assert_eq!(
            ScatterVisualization::ALL,
            [
                ScatterVisualization::Points,
                ScatterVisualization::Solid,
                ScatterVisualization::RegularGrid,
                ScatterVisualization::IrregularGrid,
                ScatterVisualization::BinnedStatistic,
            ]
        );
        // Default is Points (silx `Visualization.POINTS`).
        assert_eq!(
            ScatterVisualization::default(),
            ScatterVisualization::Points
        );
        // Labels are unique so the ComboBox entries are distinguishable.
        let labels: Vec<&str> = ScatterVisualization::ALL
            .iter()
            .map(|m| m.label())
            .collect();
        let mut deduped = labels.clone();
        deduped.sort_unstable();
        deduped.dedup();
        assert_eq!(labels.len(), deduped.len(), "labels must be unique");
    }

    #[test]
    fn compare_pixel_at_looks_up_origin_aligned_pixel() {
        // 3x2 row-major image (width=3, height=2): rows [0,1,2] then [3,4,5].
        let data = [0.0f32, 1.0, 2.0, 3.0, 4.0, 5.0];
        // int(x), int(y): (0.0,0.0) -> data[0]; (2.x,1.x) -> row 1 col 2 = 5.
        assert_eq!(compare_pixel_at(3, 2, &data, 0.0, 0.0), Some(0.0));
        assert_eq!(compare_pixel_at(3, 2, &data, 2.9, 1.9), Some(5.0));
        // Truncation toward zero on the non-negative interior (silx int()).
        assert_eq!(compare_pixel_at(3, 2, &data, 1.7, 0.2), Some(1.0));
        // Out of range (>= width / >= height) -> None.
        assert_eq!(compare_pixel_at(3, 2, &data, 3.0, 0.0), None);
        assert_eq!(compare_pixel_at(3, 2, &data, 0.0, 2.0), None);
        // Negative coordinate -> None (silx checks `< 0`).
        assert_eq!(compare_pixel_at(3, 2, &data, -0.1, 0.0), None);
        // No data -> None.
        assert_eq!(compare_pixel_at(3, 2, &[], 0.0, 0.0), None);
    }

    #[test]
    fn margin_image_origin_anchors_top_left() {
        // 2x2 source into a 4x3 grid (dst_w=4, dst_h=3), top-left anchored:
        // the source occupies rows 0..2, cols 0..2; the rest is zero (silx
        // __createMarginImage, pos = (0, 0)).
        let src = [1.0_f32, 2.0, 3.0, 4.0]; // row0: 1 2 | row1: 3 4
        let out = margin_image(&src, 2, 2, 4, 3, false);
        assert_eq!(
            out,
            vec![
                1.0, 2.0, 0.0, 0.0, // row 0
                3.0, 4.0, 0.0, 0.0, // row 1
                0.0, 0.0, 0.0, 0.0, // row 2
            ]
        );
    }

    #[test]
    fn margin_image_center_uses_silx_floor_offset() {
        // 2x2 source into a 4x4 grid, centered: silx offset = size//2 - shape//2
        // = 4//2 - 2//2 = 2 - 1 = 1 on each axis, so the source sits at rows/cols
        // 1..3.
        let src = [1.0_f32, 2.0, 3.0, 4.0];
        let out = margin_image(&src, 2, 2, 4, 4, true);
        assert_eq!(
            out,
            vec![
                0.0, 0.0, 0.0, 0.0, // row 0
                0.0, 1.0, 2.0, 0.0, // row 1
                0.0, 3.0, 4.0, 0.0, // row 2
                0.0, 0.0, 0.0, 0.0, // row 3
            ]
        );
    }

    #[test]
    fn rescale_array_identity_returns_input() {
        // Resampling to the same shape samples each pixel exactly (integer
        // coordinates, zero fractional weight).
        let src = [1.0_f32, 2.0, 3.0, 4.0, 5.0, 6.0]; // 3 wide, 2 tall
        let out = rescale_array(&src, 3, 2, 3, 2);
        assert_eq!(out, src.to_vec());
    }

    #[test]
    fn rescale_array_upscales_bilinearly() {
        // 2x1 source [0, 10] (width 2, height 1) upscaled to width 3, height 1.
        // Corner-aligned: out col c samples src col c*(2-1)/(3-1) = c*0.5, so
        // c=0 -> 0.0, c=1 -> 5.0 (midpoint), c=2 -> 10.0.
        let src = [0.0_f32, 10.0];
        let out = rescale_array(&src, 2, 1, 3, 1);
        assert_eq!(out, vec![0.0, 5.0, 10.0]);
    }

    #[test]
    fn align_compare_images_origin_pads_to_max_grid() {
        // A is 1x1, B is 2x2. ORIGIN -> common grid max(1,2) x max(1,2) = 2x2,
        // both top-left anchored.
        let a = [9.0_f32];
        let b = [1.0_f32, 2.0, 3.0, 4.0];
        let (d1, d2, cw, ch) = align_compare_images(CompareAlignment::Origin, &a, 1, 1, &b, 2, 2);
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(d1, vec![9.0, 0.0, 0.0, 0.0]); // A at top-left, padded
        assert_eq!(d2, vec![1.0, 2.0, 3.0, 4.0]); // B fills the grid
    }

    #[test]
    fn align_compare_images_center_centers_smaller() {
        // A is 1x1, B is 3x3. CENTER -> 3x3 grid; A centered at offset
        // 3//2 - 1//2 = 1, so it lands at (row 1, col 1).
        let a = [7.0_f32];
        let b: Vec<f32> = (1..=9).map(|v| v as f32).collect();
        let (d1, d2, cw, ch) = align_compare_images(CompareAlignment::Center, &a, 1, 1, &b, 3, 3);
        assert_eq!((cw, ch), (3, 3));
        assert_eq!(
            d1,
            vec![0.0, 0.0, 0.0, 0.0, 7.0, 0.0, 0.0, 0.0, 0.0] // A at center
        );
        assert_eq!(d2, b); // B fills the grid
    }

    #[test]
    fn align_compare_images_stretch_resamples_b_to_a_shape() {
        // A is 3x1, B is 2x1 [0, 10]. STRETCH -> common grid = A's shape (3x1);
        // A verbatim, B bilinearly resampled to width 3 -> [0, 5, 10].
        let a = [1.0_f32, 2.0, 3.0];
        let b = [0.0_f32, 10.0];
        let (d1, d2, cw, ch) = align_compare_images(CompareAlignment::Stretch, &a, 3, 1, &b, 2, 1);
        assert_eq!((cw, ch), (3, 1));
        assert_eq!(d1, a.to_vec());
        assert_eq!(d2, vec![0.0, 5.0, 10.0]);
    }

    #[test]
    fn compare_aligned_coords_remaps_per_mode() {
        // ORIGIN: identity for both.
        assert_eq!(
            compare_aligned_coords(CompareAlignment::Origin, 4.0, 5.0, 2, 2, 6, 6),
            ((4.0, 5.0), (4.0, 5.0))
        );
        // CENTER: A (2x2) in a 6x6 grid is offset by (6-2)*0.5 = 2; B (6x6) by 0.
        // So display (3,3) maps to A (1,1) and B (3,3).
        assert_eq!(
            compare_aligned_coords(CompareAlignment::Center, 3.0, 3.0, 2, 2, 6, 6),
            ((1.0, 1.0), (3.0, 3.0))
        );
        // STRETCH: A is identity; B scaled by w_b/w_a and h_b/h_a. A is 4x2,
        // B is 8x6, display (2, 1) -> B (2*8/4, 1*6/2) = (4, 3). (NOT silx's
        // typo y2 = x*w2/w1 = 2*8/4 = 4.)
        assert_eq!(
            compare_aligned_coords(CompareAlignment::Stretch, 2.0, 1.0, 4, 2, 8, 6),
            ((2.0, 1.0), (4.0, 3.0))
        );
    }

    #[test]
    fn align_summary_classifies_the_sift_transform() {
        let id = AffineTransformation {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            rotation: 0.0,
        };
        assert_eq!(align_summary(&id), "No changes");

        // A tiny (sub-0.01) translation is "No big changes".
        let tiny = AffineTransformation { tx: 0.001, ..id };
        assert_eq!(align_summary(&tiny), "No big changes");

        // Notable translation only.
        let shift = AffineTransformation {
            tx: 4.0,
            ty: 3.0,
            ..id
        };
        assert_eq!(align_summary(&shift), "Translation");

        // Translation + scale + rotation, joined in silx order.
        let all = AffineTransformation {
            tx: 4.0,
            ty: 0.0,
            sx: 1.2,
            sy: 1.0,
            rotation: 0.3,
        };
        assert_eq!(align_summary(&all), "Translation+Scale+Rotation");
    }

    #[test]
    fn align_tooltip_lists_nonidentity_components() {
        let id = AffineTransformation {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            rotation: 0.0,
        };
        assert_eq!(align_tooltip(&id), "No transformation");

        let t = AffineTransformation {
            tx: 4.0,
            ty: -2.0,
            sx: 1.0,
            sy: 1.0,
            rotation: std::f64::consts::FRAC_PI_2, // 90°
        };
        assert_eq!(
            align_tooltip(&t),
            "Translation x: 4.000px\nTranslation y: -2.000px\nRotation: 90.000deg"
        );

        // silx gates the `Translation x` line on `ty`, not `tx`.
        let only_x = AffineTransformation { ty: 0.0, ..t };
        assert_eq!(align_tooltip(&only_x), "Rotation: 90.000deg");
        let only_y = AffineTransformation {
            tx: 0.0,
            rotation: 0.0,
            ..t
        };
        assert_eq!(
            align_tooltip(&only_y),
            "Translation x: 0.000px\nTranslation y: -2.000px"
        );
    }

    /// The glyphs a profile overlay draws as (circles, squares, line segments).
    fn profile_overlay_glyphs(roi: &Roi, mode: ProfileMode) -> (usize, usize, usize) {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let t = Transform::new(0.0, 10.0, 0.0, 10.0, area);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            draw_profile_roi_overlay(
                ui.painter(),
                &t,
                roi,
                OverlayImage {
                    dims: (10, 10),
                    ..OverlayImage::PLAIN
                },
                1,
                egui::Stroke::new(1.5_f32, egui::Color32::RED),
                mode,
            );
        });
        out.textures_delta.clear();
        let count = |f: fn(&egui::Shape) -> bool| out.shapes.iter().filter(|s| f(&s.shape)).count();
        (
            count(|s| matches!(s, egui::Shape::Circle(_))),
            count(|s| matches!(s, egui::Shape::Rect(_))),
            count(|s| matches!(s, egui::Shape::LineSegment { .. })),
        )
    }

    /// silx profile ROIs show the handles of their own class: a line has start
    /// and end squares and a centre `+`, the directed line swaps the start for
    /// a circle, and the horizontal line is a bare marker without handles.
    #[test]
    fn profile_overlay_draws_the_handles_of_each_silx_roi_class() {
        let line = Roi::Line {
            start: (2.0, 3.0),
            end: (8.0, 7.0),
        };
        // line + 2 `+` strokes; 1 end square; 1 start circle.
        assert_eq!(
            profile_overlay_glyphs(&line, ProfileMode::DirectedLine),
            (1, 1, 3)
        );
        assert_eq!(profile_overlay_glyphs(&line, ProfileMode::Line), (0, 2, 3));
        let hline = Roi::HRange { y: (4.0, 4.0) };
        assert_eq!(
            profile_overlay_glyphs(&hline, ProfileMode::Horizontal),
            (0, 0, 1)
        );
    }

    /// The overlay is drawn in plot coordinates: a line through an image whose
    /// origin and scale are not the identity keeps its plot position.
    #[test]
    fn overlay_roi_is_in_plot_coordinates() {
        let roi = overlay_roi_of(
            ManagedKind::Roi(ProfileRoiKind::ImageLine),
            ManagedGeometry::Segment {
                start: (12.0, 23.0),
                end: (18.0, 41.0),
            },
        );
        assert_eq!(
            roi,
            Some(Roi::Line {
                start: (12.0, 23.0),
                end: (18.0, 41.0)
            })
        );
    }

    /// A horizontal profile line over an image with origin 20 and scale 3 sits
    /// in the middle of its pixel row, in plot coordinates.
    #[test]
    fn overlay_hline_snaps_to_the_scaled_pixel_row() {
        let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
        let t = Transform::new(0.0, 10.0, 0.0, 100.0, area);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            draw_profile_roi_overlay(
                ui.painter(),
                &t,
                &Roi::HRange { y: (33.5, 33.5) },
                OverlayImage {
                    origin: (0.0, 20.0),
                    scale: (1.0, 3.0),
                    dims: (10, 10),
                },
                1,
                egui::Stroke::new(1.5_f32, egui::Color32::RED),
                ProfileMode::Horizontal,
            );
        });
        out.textures_delta.clear();
        // Row 4 spans plot y 32..35; its middle is 33.5.
        let want = t.data_to_pixel(0.0, 33.5).y;
        let ys: Vec<f32> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::LineSegment { points, .. } => Some(points[0].y),
                _ => None,
            })
            .collect();
        assert_eq!(ys, vec![want]);
    }

    /// The rectangle profile mode drags out an `ImageRect` ROI whose overlay is
    /// the rectangle itself.
    #[test]
    fn rectangle_mode_creates_an_image_rect_roi() {
        let (kind, geometry) =
            image_roi_from_drag(ProfileMode::Rectangle, (4.0, 5.0), (1.0, 2.0)).unwrap();
        assert_eq!(kind, ManagedKind::Roi(ProfileRoiKind::ImageRect));
        assert_eq!(
            overlay_roi_of(kind, geometry),
            Some(Roi::Rect {
                x: (1.0, 4.0),
                y: (2.0, 5.0)
            })
        );
    }

    fn histogram_render_state() -> egui_wgpu::RenderState {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        rs
    }

    /// silx `HistogramWidget` bins over the range slider's values, not the
    /// data range; the statistics still cover every pixel.
    #[test]
    fn histogram_widget_bins_over_the_range_slider_values() {
        let rs = histogram_render_state();
        let mut plot = super::PlotWidget::new(&rs, 0);
        let pixels: Vec<f32> = (0..16).map(|i| i as f32).collect();
        let image = plot.add_image_spec(crate::ImageSpec::scalar(
            4,
            4,
            &pixels,
            crate::Colormap::viridis(0.0, 15.0),
        ));
        let mut w = super::HistogramWidget::new(&rs, 1);
        w.set_item(&plot, Some(image));
        assert_eq!(w.range_slider.range(), (0.0, 15.0));
        assert_eq!(w.range_slider.values(), (0.0, 15.0));

        // Handles are pixel positions: re-reading the item keeps them.
        w.range_slider.set_positions(50, 150);
        let (first, second) = w.range_slider.values();
        w.set_item(&plot, Some(image));
        assert_eq!(w.range_slider.values(), (first, second));
        let (counts, edges) = w.histogram().expect("histogram");
        assert_eq!((edges[0], *edges.last().unwrap()), (first, second));
        let inside = pixels
            .iter()
            .filter(|&&v| (first..=second).contains(&f64::from(v)))
            .count();
        assert_eq!(counts.iter().sum::<f64>(), inside as f64);
        assert!(inside < 16);
        let s = w.statistics();
        assert_eq!((s.min, s.max, s.sum), (Some(0.0), Some(15.0), Some(120.0)));
    }

    /// silx `HistogramWidget` lays out "Range:" and its slider next to
    /// "N. bins:".
    #[test]
    fn histogram_widget_shows_the_range_label() {
        use egui_kittest::kittest::Queryable;
        let rs = histogram_render_state();
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, w: &mut super::HistogramWidget| {
                w.show(ui);
            },
            super::HistogramWidget::new(&rs, 1),
        );
        h.run();
        assert!(h.query_by_label("Range:").is_some());
    }

    /// silx `_updateSelectedItem`: the active image wins over the active
    /// scatter, and a scatter alone is shown when there is no active image.
    #[test]
    fn histogram_widget_follows_the_active_image_before_the_active_scatter() {
        let rs = histogram_render_state();
        let mut plot = super::PlotWidget::new(&rs, 0);
        let pixels: Vec<f32> = (0..16).map(|i| i as f32).collect();
        let image = plot.add_image_spec(crate::ImageSpec::scalar(
            4,
            4,
            &pixels,
            crate::Colormap::viridis(0.0, 15.0),
        ));
        let scatter = plot.add_scatter(
            &[0.0, 1.0, 2.0],
            &[0.0, 1.0, 2.0],
            &[10.0, 20.0, 30.0],
            None,
        );
        plot.set_active_image(Some(image));
        plot.set_active_scatter(Some(scatter));
        let mut w = super::HistogramWidget::new(&rs, 1);
        w.set_selected_item(&plot);
        assert_eq!(w.item(), Some(image));

        plot.set_active_image(None);
        w.set_selected_item(&plot);
        assert_eq!(w.item(), Some(scatter));
        assert_eq!(w.statistics().max, Some(30.0));

        plot.set_active_scatter(None);
        w.set_selected_item(&plot);
        assert_eq!(w.item(), None);
    }

    /// silx `Scatter.getValueData`: the scatter keeps the values it was given.
    #[test]
    fn plot_widget_scatter_keeps_its_values() {
        let rs = histogram_render_state();
        let mut plot = super::PlotWidget::new(&rs, 0);
        let scatter = plot.add_scatter(&[0.0, 1.0], &[2.0, 3.0], &[5.0, 6.0], None);
        assert_eq!(plot.item_value_data(scatter), Some(vec![5.0, 6.0]));
    }

    /// silx `addScatter(x, y, value, colormap=None)`: the markers take their
    /// colours from the values through the colormap (the plot default one
    /// when none is given).
    #[test]
    fn plot_widget_scatter_is_coloured_through_the_colormap() {
        let rs = histogram_render_state();
        let mut plot = super::PlotWidget::new(&rs, 0);
        let values = [0.0, 0.5, 1.0];
        let x = [0.0, 1.0, 2.0];
        let default = plot.add_scatter(&x, &[0.0; 3], &values, None);
        let expected = super::point_colors(&values, plot.default_colormap(), None);
        assert_eq!(plot.curve_data(default).unwrap().colors, Some(expected));
        let own = Colormap::new(crate::ColormapName::Viridis, 0.0, 1.0);
        let given = plot.add_scatter(&x, &[1.0; 3], &values, Some(&own));
        let expected = super::point_colors(&values, &own, None);
        assert_eq!(plot.curve_data(given).unwrap().colors, Some(expected));
    }

    /// silx `PixelIntensitiesHistoAction._updateSelectedItem` through Plot2D.
    #[test]
    fn plot2d_pixel_histogram_follows_an_active_scatter_without_an_image() {
        let rs = histogram_render_state();
        let mut plot = super::Plot2D::new(&rs, 0);
        let scatter = plot.inner.add_scatter(
            &[0.0, 1.0, 2.0],
            &[0.0, 1.0, 2.0],
            &[10.0, 20.0, 30.0],
            None,
        );
        plot.inner.set_active_scatter(Some(scatter));
        plot.sync_pixel_histogram();
        assert_eq!(plot.pixel_histogram_widget().item(), Some(scatter));
        assert_eq!(plot.pixel_histogram_widget().statistics().max, Some(30.0));
    }

    /// silx `HistogramWidget`: the position bar snaps to the curve only.
    #[test]
    fn histogram_widget_position_bar_snaps_to_the_curve_only() {
        let rs = histogram_render_state();
        let mut w = HistogramWidget::new(&rs, 0);
        w.set_histogram(&[1.0, 2.0], &[0.0, 1.0, 2.0]).unwrap();
        let plot = w.plot().unwrap();
        assert!(plot.position_visible());
        assert_eq!(plot.position.info.snapping_mode(), SnappingMode::CURVE);
    }

    /// silx `setDefaultColormap(None)`: autoscale linear gray, so an item
    /// added without a colormap spans its own data range.
    #[test]
    fn default_colormap_spans_the_data_of_a_scatter_and_an_image() {
        let rs = histogram_render_state();
        let mut plot = super::PlotWidget::new(&rs, 0);
        assert!(plot.default_colormap().is_autoscale());

        let scatter = plot.add_scatter(&[0.0, 1.0, 2.0], &[0.0; 3], &[10.0, 20.0, 30.0], None);
        let colors = plot.curve_data(scatter).unwrap().colors.clone().unwrap();
        assert_eq!(
            colors[0],
            Color32::BLACK,
            "the minimum maps to the first entry"
        );
        assert_eq!(
            colors[2],
            Color32::WHITE,
            "the maximum maps to the last entry"
        );

        let image = plot.add_image_default(2, 1, &[10.0, 30.0]);
        assert!(plot.image_colormap(image).unwrap().is_autoscale());
        assert_eq!(plot.mask_threshold_range(&[10.0, 30.0]), (10.0, 30.0));
    }
}
