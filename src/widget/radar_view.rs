//! Miniature overview widget, porting silx `RadarView`.
//!
//! A [`RadarView`] paints a small box showing the full data extent (gray fill,
//! white outline) with an inner draggable rectangle (blue outline) marking the
//! current visible viewport. Dragging the inner rect emits the new viewport
//! limits so the caller can pan the real plot.
//!
//! Faithful to `silx/gui/plot/tools/RadarView.py:139-360`:
//!
//! - coordinates are as in `QGraphicsView`: x left→right, y top→bottom
//!   (`RadarView` class docstring, lines 143-145);
//! - the data and visible rects are kept in data coordinates and fitted into
//!   the widget preserving aspect ratio and centered
//!   (`fitInView(itemsBoundingRect, KeepAspectRatio)`, lines 223/233/243);
//! - dragging the inner rect is clamped by `_DraggableRectItem.itemChange`
//!   (lines 82-125): when the visible rect is no wider/taller than the data
//!   it stays inside the data; when it is wider/taller the data stays inside
//!   it;
//! - the drag emits `(left, top, width, height)` in data coordinates
//!   (`visibleRectDragged`, lines 116-121, 156-160), which silx forwards to
//!   `plot.setLimits(left, left+width, top, top+height)` (line 326).
//!
//! Pens/brushes mirror the silx class constants (lines 162-171): data area is
//! a light-gray fill with a white outline, the visible rect is a 2px blue
//! outline with no fill.
//!
//! The coordinate mapping, clamp, and hit-test are kept as pure functions
//! ([`DataRect`], [`RadarMapping`]) so they are unit-tested without a device.
//!
//! Integration: `ImageView` wires the full silx binding — it feeds the data
//! extent via [`RadarView::set_data_bounds`] (silx `_updateDataContent` from
//! `getDataRange`), syncs the viewport each frame via
//! [`RadarView::set_viewport_limits`] (silx `__setVisibleRectFromPlot`),
//! renders with [`RadarView::ui`], and forwards a viewport drag to
//! `Plot2D::set_limits` (silx `visibleRectDragged` → `setLimits`, lines
//! 245-359). The on-screen paint stays GPU-unverified.

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2, pos2};

/// An axis-aligned rectangle in data coordinates, mirroring the silx
/// `(left, top, width, height)` tuple used by `setDataRect` / `setVisibleRect`
/// (`RadarView.py:226-243`).
///
/// As in `QGraphicsView`, `left` is the minimum x, `top` is the minimum y, and
/// y increases downward; `width` and `height` are non-negative extents. The
/// rectangle therefore spans `[left, left + width] × [top, top + height]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataRect {
    /// Minimum x (the left edge).
    pub left: f64,
    /// Minimum y (the top edge; y increases downward as in `QGraphicsView`).
    pub top: f64,
    /// Width (`x` extent); non-negative.
    pub width: f64,
    /// Height (`y` extent); non-negative.
    pub height: f64,
}

impl DataRect {
    /// A rectangle from its `(left, top, width, height)` data-space tuple,
    /// matching the silx `setDataRect` / `setVisibleRect` argument order.
    pub fn new(left: f64, top: f64, width: f64, height: f64) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }

    /// Build from inclusive bounds `[x_min, x_max] × [y_min, y_max]`.
    ///
    /// The bounds are normalized so `width`/`height` are non-negative (the
    /// smaller endpoint becomes `left`/`top`).
    pub fn from_bounds(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        let (left, right) = if x_min <= x_max {
            (x_min, x_max)
        } else {
            (x_max, x_min)
        };
        let (top, bottom) = if y_min <= y_max {
            (y_min, y_max)
        } else {
            (y_max, y_min)
        };
        Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
        }
    }

    /// The right edge (`left + width`).
    pub fn right(&self) -> f64 {
        self.left + self.width
    }

    /// The bottom edge (`top + height`).
    pub fn bottom(&self) -> f64 {
        self.top + self.height
    }

    /// The union (bounding box) of `self` and `other`.
    ///
    /// Mirrors `QGraphicsScene.itemsBoundingRect()`, which the silx widget
    /// fits into the view: it is the smallest rect covering both items
    /// (`RadarView.py:223`).
    pub fn union(&self, other: &DataRect) -> DataRect {
        let left = self.left.min(other.left);
        let top = self.top.min(other.top);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        DataRect {
            left,
            top,
            width: right - left,
            height: bottom - top,
        }
    }

    /// `self` grown by `pad` on every side.
    fn inflate(&self, pad: f64) -> DataRect {
        DataRect::new(
            self.left - pad,
            self.top - pad,
            self.width + 2.0 * pad,
            self.height + 2.0 * pad,
        )
    }

    /// The limits tuple `(x_min, x_max, y_min, y_max)` silx forwards to
    /// `plot.setLimits` after a drag (`RadarView.py:326`).
    pub fn limits(&self) -> (f64, f64, f64, f64) {
        (self.left, self.right(), self.top, self.bottom())
    }
}

/// The aspect-preserving fit from data coordinates onto a widget pixel rect.
///
/// Mirrors `QGraphicsView.fitInView(rect, Qt.KeepAspectRatio)`
/// (`RadarView.py:223/233/243`): a single uniform `scale` maps the data
/// bounding rect into the widget rect, and the scaled content is centered so
/// the unused axis is padded symmetrically.
///
/// The mapping is `widget = data * scale + offset` per axis, with the same
/// `scale` on both axes. Both axes increase in the same direction (x
/// left→right, y top→bottom), matching the silx default `QGraphicsView`
/// orientation before any `scale(1, -1)` Y inversion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadarMapping {
    /// Uniform data→pixel scale (pixels per data unit). Always finite and
    /// strictly positive.
    pub scale: f64,
    /// Pixel offset added after scaling the data x.
    pub offset_x: f64,
    /// Pixel offset added after scaling the data y.
    pub offset_y: f64,
    /// Whether data y grows upward on screen (silx `scale(1, -1)`).
    pub flip_y: bool,
}

impl RadarMapping {
    /// Compute the aspect-preserving, centered fit of `bounds` into the pixel
    /// `widget` rect.
    ///
    /// Degenerate `bounds` (zero or non-finite width/height) fall back to a
    /// `scale` of `1.0` so the mapping stays invertible; the content is then
    /// centered on the widget. This matches silx tolerating a 1×1 default data
    /// rect (`RadarView.py:179-184`) before any real data arrives.
    pub fn fit(bounds: &DataRect, widget: Rect) -> RadarMapping {
        Self::fit_with(bounds, widget, false)
    }

    /// [`fit`](Self::fit), with data y growing upward on screen when `flip_y`
    /// (silx flips the view with `scale(1, -1)` before `fitInView`).
    pub fn fit_with(bounds: &DataRect, widget: Rect, flip_y: bool) -> RadarMapping {
        Self::fit_about(bounds, bounds, widget, flip_y)
    }

    /// Scale `bounds` into `widget` (`fitInView`) and centre `scene`, the
    /// scene rect the view scrolls over, in it. The translation is a whole
    /// number of pixels from the widget corner, as Qt's scroll bars make it.
    pub fn fit_about(
        bounds: &DataRect,
        scene: &DataRect,
        widget: Rect,
        flip_y: bool,
    ) -> RadarMapping {
        let w = widget.width() as f64;
        let h = widget.height() as f64;

        let bw = bounds.width;
        let bh = bounds.height;

        let scale = if bw.is_finite() && bh.is_finite() && bw > 0.0 && bh > 0.0 {
            (w / bw).min(h / bh)
        } else if bw.is_finite() && bw > 0.0 {
            w / bw
        } else if bh.is_finite() && bh > 0.0 {
            h / bh
        } else {
            1.0
        };
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };

        let centre_x = scene.left + scene.width * 0.5;
        let centre_y = scene.top + scene.height * 0.5;
        let (left, top) = (widget.left() as f64, widget.top() as f64);
        let offset_x = left + (w * 0.5 - centre_x * scale).floor();
        let offset_y = if flip_y {
            top + (h * 0.5 + centre_y * scale).floor()
        } else {
            top + (h * 0.5 - centre_y * scale).floor()
        };

        RadarMapping {
            scale,
            offset_x,
            offset_y,
            flip_y,
        }
    }

    /// Map a data-space point to its widget pixel position.
    pub fn data_to_widget(&self, x: f64, y: f64) -> Pos2 {
        pos2(
            (x * self.scale + self.offset_x) as f32,
            (y * self.y_scale() + self.offset_y) as f32,
        )
    }

    /// Map a widget pixel position back to data space (inverse of
    /// [`Self::data_to_widget`]).
    pub fn widget_to_data(&self, p: Pos2) -> (f64, f64) {
        (
            (p.x as f64 - self.offset_x) / self.scale,
            (p.y as f64 - self.offset_y) / self.y_scale(),
        )
    }

    /// Signed data→pixel scale along y.
    fn y_scale(&self) -> f64 {
        if self.flip_y { -self.scale } else { self.scale }
    }

    /// Map a data-space rectangle to its widget pixel rect.
    pub fn data_rect_to_widget(&self, r: &DataRect) -> Rect {
        let min = self.data_to_widget(r.left, r.top);
        let max = self.data_to_widget(r.right(), r.bottom());
        Rect::from_two_pos(min, max)
    }
}

/// Clamp a candidate viewport top-left so the viewport stays consistent with
/// the data extent on drag.
///
/// Faithful to `_DraggableRectItem.itemChange` (`RadarView.py:82-110`): the
/// constraint rectangle is the data extent `[xMin, xMax] × [yMin, yMax]`.
///
/// Per axis, given the candidate position `pos` and the viewport extent
/// `size`:
/// - when the viewport is **no larger** than the data (`size <= xMax - xMin`),
///   the viewport is kept *inside* the data: `pos` is clamped to
///   `[xMin, xMax - size]`;
/// - when the viewport is **larger** than the data, the data is kept *inside*
///   the viewport: `pos` is clamped to `[xMax - size, xMin]` (note the
///   reversed bounds).
///
/// `viewport.width` / `viewport.height` are preserved; only `left` / `top`
/// move. Returns the clamped viewport.
pub fn clamp_viewport(viewport: DataRect, data_extent: &DataRect) -> DataRect {
    let x_min = data_extent.left;
    let x_max = data_extent.right();
    let y_min = data_extent.top;
    let y_max = data_extent.bottom();

    let left = clamp_axis(viewport.left, viewport.width, x_min, x_max);
    let top = clamp_axis(viewport.top, viewport.height, y_min, y_max);

    DataRect {
        left,
        top,
        width: viewport.width,
        height: viewport.height,
    }
}

/// Clamp one axis position, mirroring the per-axis branch of
/// `_DraggableRectItem.itemChange` (`RadarView.py:90-110`).
fn clamp_axis(pos: f64, size: f64, lo: f64, hi: f64) -> f64 {
    if size <= (hi - lo) {
        // Viewport fits within the data: keep it inside [lo, hi - size].
        if pos < lo {
            lo
        } else if pos > hi - size {
            hi - size
        } else {
            pos
        }
    } else {
        // Viewport is wider than the data: keep the data inside the viewport,
        // i.e. clamp to the reversed range [hi - size, lo].
        if pos > lo {
            lo
        } else if pos < hi - size {
            hi - size
        } else {
            pos
        }
    }
}

/// Whether the widget pixel point `p` lies inside the viewport pixel `rect`.
///
/// Used for the drag hit-test: silx makes only the visible rect movable
/// (`_DraggableRectItem`, `RadarView.py:49`), so a drag is captured only when
/// it starts on that rect.
pub fn point_in_rect(rect: Rect, p: Pos2) -> bool {
    rect.contains(p)
}

/// Margin Qt's `QGraphicsView.fitInView` leaves on each side, in pixels.
const FIT_IN_VIEW_MARGIN: f32 = 2.0;
/// Half of the data rect's default 1 px `QPen` (`RadarView.py:162`).
const DATA_PEN_HALF_WIDTH: f64 = 0.5;
/// Half of the 2 px visible and active-item pens (`RadarView.py:165-169`).
const WIDE_PEN_HALF_WIDTH: f64 = 1.0;
/// The upper limit of a new plot's axes (0 to 100).
const PLOT_INITIAL_LIMIT: f64 = 100.0;
/// `QGraphicsView` background: the palette base colour (white).
const BACKGROUND: Color32 = Color32::WHITE;
/// Light-gray fill of the data area (silx `_DATA_BRUSH = QColor("light gray")`,
/// `RadarView.py:163`).
const DATA_FILL: Color32 = Color32::from_rgb(0xD3, 0xD3, 0xD3);
/// White outline of the data area (silx `_DATA_PEN = QColor("white")`,
/// `RadarView.py:162`).
const DATA_STROKE: Color32 = Color32::WHITE;
/// Blue 2px outline of the visible rect (silx `_VISIBLE_PEN`,
/// `RadarView.py:168-169`).
const VISIBLE_STROKE: Color32 = Color32::BLUE;
/// Tooltip of the widget (silx `_TOOLTIP`).
const TOOLTIP: &str = "Radar View:\nBlue contour: Visible area\nGray area: The image";
/// Default widget size in points (silx `_PIXMAP_SIZE = 256`,
/// `RadarView.py:174`).
pub const DEFAULT_SIZE: f32 = 256.0;

/// The plot's active items whose bounds the radar outlines (silx
/// `_imageRect`, `_scatterRect`, `_curveRect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadarActiveItem {
    /// The active image.
    Image,
    /// The active scatter.
    Scatter,
    /// The active curve.
    Curve,
}

/// One active-item rect item. Hiding it leaves it where it was, still part of
/// the scene's bounds.
#[derive(Clone, Copy, Debug)]
struct ActiveRect {
    rect: DataRect,
    visible: bool,
}

impl ActiveRect {
    fn shown(&self) -> Option<DataRect> {
        self.visible.then_some(self.rect)
    }
}

/// A miniature overview of a 2D plot: the full data extent with a draggable
/// inner rectangle marking the current viewport.
///
/// Ports silx `RadarView` (`RadarView.py:139-360`). The widget keeps both
/// rectangles in data coordinates ([`DataRect`]); [`RadarView::ui`] fits them
/// into the allotted pixel rect preserving aspect ratio, paints the extent and
/// viewport, and — while the user drags the inner rect — updates the stored
/// viewport (clamped inside the extent) and returns the new limits so the
/// caller can pan the real plot.
#[derive(Clone, Debug)]
pub struct RadarView {
    /// The full data extent (silx `_dataRect`, set via `setDataRect`).
    pub data_extent: DataRect,
    /// The current visible viewport (silx `_visibleRect`, set via
    /// `setVisibleRect`).
    pub viewport: DataRect,
    /// Plot Y axis inverted (y grows downward); `false` flips the view.
    y_inverted: bool,
    /// Outline colour of the active-item rects (silx `_ACTIVEDATA_PEN`).
    active_item_color: Color32,
    /// The rects of the active image / scatter / curve.
    active_rects: [ActiveRect; 3],
    /// silx `QGraphicsScene.sceneRect()`, left unset: the union of every
    /// `itemsBoundingRect` the scene has had, so it only grows. The view
    /// centres this rect, not the current items.
    scene_rect: DataRect,
    /// silx `_DraggableRectItem._constraint`: the rect a drag is held to,
    /// empty at the origin until a data extent is set.
    constraint: DataRect,
    /// Where the visible rect was grabbed, relative to its top-left, while dragged.
    grab: Option<(f64, f64)>,
    /// The pixel rect [`Self::ui`] last allocated (silx `QWidget.geometry`).
    rect: Rect,
}

impl Default for RadarView {
    fn default() -> Self {
        // silx initializes both rects to a 1×1 unit square
        // (`RadarView.py:179-195`).
        let mut view = Self {
            data_extent: DataRect::new(0.0, 0.0, 1.0, 1.0),
            viewport: DataRect::new(0.0, 0.0, 1.0, 1.0),
            y_inverted: true,
            active_item_color: Color32::BLACK,
            active_rects: [ActiveRect {
                rect: DataRect::new(0.0, 0.0, 1.0, 1.0),
                visible: false,
            }; 3],
            // Inside the first items' bounds, which it then grows to.
            scene_rect: DataRect::new(0.0, 0.0, 1.0, 1.0),
            constraint: DataRect::new(0.0, 0.0, 0.0, 0.0),
            grab: None,
            rect: Rect::ZERO,
        };
        // `setPlotWidget` shows the visible rect at the plot's initial limits
        // before any data arrives.
        view.set_viewport(DataRect::from_bounds(
            0.0,
            PLOT_INITIAL_LIMIT,
            0.0,
            PLOT_INITIAL_LIMIT,
        ));
        view
    }
}

impl RadarView {
    /// A radar view with the given data extent and an initial viewport equal
    /// to the full extent.
    pub fn new(data_extent: DataRect) -> Self {
        let mut view = Self::default();
        view.set_data_extent(data_extent);
        view.set_viewport(data_extent);
        view
    }

    /// The pixel rect the widget occupied in the last [`Self::ui`] call.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The outline colour of the active-item rects (silx
    /// `getActiveItemColor`); black by default.
    pub fn active_item_color(&self) -> Color32 {
        self.active_item_color
    }

    /// Set the outline colour of the active-item rects (silx
    /// `setActiveItemColor`); the data and visible rects are unaffected.
    pub fn set_active_item_color(&mut self, color: Color32) {
        self.active_item_color = color;
    }

    /// The outline rect currently shown for the active `item`, or `None`
    /// when hidden.
    pub fn active_item_bounds(&self, item: RadarActiveItem) -> Option<DataRect> {
        self.active_rects[item as usize].shown()
    }

    /// Follow `plot` the way silx `setPlotWidget` does (RadarView.py:276-330):
    /// the data extent is the plot's data range, the viewport its axis
    /// limits, the active image / scatter / curve outlines their item bounds,
    /// and the view is flipped with the plot's Y inversion. Call once per
    /// frame before [`Self::ui`]; the host sets none of these itself.
    pub fn follow_plot(&mut self, plot: &crate::widget::high_level::PlotWidget) {
        let range = plot.plot().data_range();
        let (x0, x1) = range.x.unwrap_or((0.0, 0.0));
        let (y0, y1) = range.y.unwrap_or((0.0, 0.0));
        self.set_data_bounds(x0, x1, y0, y1);
        for (item, handle) in [
            (RadarActiveItem::Image, plot.active_image()),
            (RadarActiveItem::Scatter, plot.active_scatter()),
            (RadarActiveItem::Curve, plot.active_curve()),
        ] {
            let bounds = handle
                .and_then(|h| plot.item_bounds(h))
                // An axis the item sets no end of has no rect to outline.
                .filter(|&(x0, x1, y0, y1)| [x0, x1, y0, y1].iter().all(|v| v.is_finite()))
                .map(|(x0, x1, y0, y1)| DataRect::from_bounds(x0, x1, y0, y1));
            self.set_active_item_bounds(item, bounds);
        }
        let (xmin, xmax) = plot.x_limits();
        if let Some((ymin, ymax)) = plot.y_limits(crate::core::transform::YAxis::Left) {
            self.set_viewport_limits(xmin, xmax, ymin, ymax);
        }
        self.set_y_inverted(plot.is_y_inverted());
    }

    /// Show the outline of the active `item` at `bounds` in data coordinates,
    /// or hide it with `None` (silx `__updateItem`).
    pub fn set_active_item_bounds(&mut self, item: RadarActiveItem, bounds: Option<DataRect>) {
        let rect = &mut self.active_rects[item as usize];
        rect.visible = bounds.is_some();
        rect.rect = bounds.unwrap_or(rect.rect);
        self.grow_scene_rect();
    }

    /// Match the connected plot's Y direction (silx `_updateYAxisInverted`,
    /// `RadarView.py:272-283`): the radar y axis points down, so it is flipped
    /// when the plot's Y axis is *not* inverted. `true` by default (no plot).
    pub fn set_y_inverted(&mut self, inverted: bool) {
        self.y_inverted = inverted;
    }

    /// The Y direction set by [`set_y_inverted`](Self::set_y_inverted).
    pub fn is_y_inverted(&self) -> bool {
        self.y_inverted
    }

    /// Set the data extent (silx `setDataRect`, `RadarView.py:226-233`).
    pub fn set_data_extent(&mut self, data_extent: DataRect) {
        self.data_extent = data_extent;
        self.constraint = data_extent;
        self.grow_scene_rect();
    }

    /// Set the data extent from inclusive bounds `[x_min, x_max] × [y_min,
    /// y_max]` (the form silx's `_updateDataContent` derives from
    /// `getDataRange`, `RadarView.py:333-336`).
    pub fn set_data_bounds(&mut self, x_min: f64, x_max: f64, y_min: f64, y_max: f64) {
        self.set_data_extent(DataRect::from_bounds(x_min, x_max, y_min, y_max));
    }

    /// Set the visible viewport (silx `setVisibleRect`,
    /// `RadarView.py:235-243`). This is the API path, so — like silx — it is
    /// *not* clamped to the data extent.
    pub fn set_viewport(&mut self, viewport: DataRect) {
        self.viewport = viewport;
        self.grow_scene_rect();
    }

    /// Set the viewport from axis limits `[x_min, x_max] × [y_min, y_max]`, the
    /// form silx derives from the plot axes in `__setVisibleRectFromPlot`
    /// (`RadarView.py:250-252`).
    pub fn set_viewport_limits(&mut self, x_min: f64, x_max: f64, y_min: f64, y_max: f64) {
        self.set_viewport(DataRect::from_bounds(x_min, x_max, y_min, y_max));
    }

    /// silx `itemsBoundingRect`: `QGraphicsRectItem.boundingRect` adds half the
    /// pen width in scene (data) units, whether or not the pen is cosmetic: 1
    /// for the 2 px visible and active pens, 0.5 for the default 1 px data pen.
    /// Hidden items count.
    fn items_bounding_rect(&self) -> DataRect {
        self.active_rects.iter().fold(
            self.data_extent
                .inflate(DATA_PEN_HALF_WIDTH)
                .union(&self.viewport.inflate(WIDE_PEN_HALF_WIDTH)),
            |u, a| u.union(&a.rect.inflate(WIDE_PEN_HALF_WIDTH)),
        )
    }

    /// Grow the scene rect over the items as they are now; called on every
    /// item update, never shrinking it.
    fn grow_scene_rect(&mut self) {
        self.scene_rect = self.scene_rect.union(&self.items_bounding_rect());
    }

    /// Compute the current data→pixel mapping for an allotted `widget` rect.
    ///
    /// Fits the union of the data extent and the viewport (silx fits
    /// `itemsBoundingRect`, the bounding box of all items including the
    /// visible rect, `RadarView.py:223`).
    pub fn mapping(&self, widget: Rect) -> RadarMapping {
        RadarMapping::fit_about(
            &self.items_bounding_rect(),
            &self.scene_rect.union(&self.items_bounding_rect()),
            widget.shrink(FIT_IN_VIEW_MARGIN),
            !self.y_inverted,
        )
    }

    /// Whether `p`, with the view in `widget`, is on the visible rect item,
    /// whose shape takes in its pen.
    fn on_visible_rect(&self, widget: Rect, p: Pos2) -> bool {
        let shape = self.viewport.inflate(WIDE_PEN_HALF_WIDTH);
        point_in_rect(self.mapping(widget).data_rect_to_widget(&shape), p)
    }

    /// Paint the overview into a `desired_size` region of `ui` and handle a
    /// drag of the inner viewport rect.
    ///
    /// While the user drags the inner rect, the stored [`viewport`](Self::viewport)
    /// is moved by the drag delta (in data space) and clamped inside the data
    /// extent ([`clamp_viewport`]); the new limits `(x_min, x_max, y_min,
    /// y_max)` are returned via [`RadarResponse::dragged_limits`] so the caller
    /// can pan the real plot. The viewport extent (width/height) is never
    /// changed by a drag, matching silx (only the position moves,
    /// `RadarView.py:241-242`).
    pub fn ui(&mut self, ui: &mut egui::Ui, desired_size: Vec2) -> RadarResponse {
        let (rect, response) = ui.allocate_exact_size(desired_size, Sense::drag());
        let response = response.on_hover_text(TOOLTIP);
        self.rect = rect;

        let mut dragged_limits = None;

        // silx moves the visible rect as a movable graphics item: only a press
        // on it grabs it, and it follows the pointer from the grabbed point.
        if response.drag_started_by(egui::PointerButton::Primary) {
            let on_viewport = ui
                .input(|i| i.pointer.press_origin())
                .filter(|&p| self.on_visible_rect(rect, p));
            self.grab = on_viewport.map(|p| {
                let (x, y) = self.mapping(rect).widget_to_data(p);
                (x - self.viewport.left, y - self.viewport.top)
            });
        }
        if !response.dragged_by(egui::PointerButton::Primary) {
            self.grab = None;
        }
        if let (Some((gx, gy)), Some(pointer)) = (self.grab, response.interact_pointer_pos()) {
            let (x, y) = self.mapping(rect).widget_to_data(pointer);
            let moved = DataRect {
                left: x - gx,
                top: y - gy,
                width: self.viewport.width,
                height: self.viewport.height,
            };
            let clamped = clamp_viewport(moved, &self.constraint);
            if clamped != self.viewport {
                self.set_viewport(clamped);
                dragged_limits = Some(clamped.limits());
            }
        }

        // silx `hoverEnterEvent`: an open hand over the visible rect, kept
        // while it is held.
        let hovered = response
            .hover_pos()
            .is_some_and(|p| self.on_visible_rect(rect, p));
        if self.grab.is_some() || hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }

        if ui.is_rect_visible(rect) {
            // Recompute the mapping after any drag so the paint reflects the
            // updated viewport (the union bounds can change when the viewport
            // is larger than the extent).
            let mapping = self.mapping(rect);
            self.paint(ui, rect, &mapping);
        }

        RadarResponse {
            response,
            dragged_limits,
        }
    }

    /// Paint the data extent (gray fill, white outline) and the viewport (blue
    /// outline) into `rect` using `mapping`.
    fn paint(&self, ui: &egui::Ui, rect: Rect, mapping: &RadarMapping) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BACKGROUND);

        // The view translation is a whole number of pixels and the pens are not
        // antialiased: Qt rounds the item corners to pixels and centres the pen on them.
        let snapped = |r: &DataRect| {
            let r = mapping.data_rect_to_widget(r);
            Rect::from_min_max(
                pos2(r.min.x.round(), r.min.y.round()),
                pos2(r.max.x.round(), r.max.y.round()),
            )
        };
        let data_px = snapped(&self.data_extent);
        painter.rect_filled(data_px, 0.0, DATA_FILL);
        painter.rect_stroke(
            data_px,
            0.0,
            Stroke::new(1.0_f32, DATA_STROKE),
            egui::StrokeKind::Middle,
        );

        for rect in self.active_rects.iter().filter_map(ActiveRect::shown) {
            painter.rect_stroke(
                snapped(&rect),
                0.0,
                Stroke::new(2.0_f32, self.active_item_color),
                egui::StrokeKind::Middle,
            );
        }

        painter.rect_stroke(
            snapped(&self.viewport),
            0.0,
            Stroke::new(2.0_f32, VISIBLE_STROKE),
            egui::StrokeKind::Middle,
        );
    }
}

/// The result of [`RadarView::ui`]: the egui [`Response`](egui::Response) plus
/// the new viewport limits when a drag moved the inner rect.
pub struct RadarResponse {
    /// The egui response of the allocated widget area.
    pub response: egui::Response,
    /// When the user dragged the viewport this frame, the new limits
    /// `(x_min, x_max, y_min, y_max)` in data coordinates, ready to forward to
    /// the real plot (silx `plot.setLimits(left, left+width, top, top+height)`,
    /// `RadarView.py:326`). `None` when no drag occurred.
    pub dragged_limits: Option<(f64, f64, f64, f64)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    const EPS: f64 = 1e-9;

    fn widget_rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0))
    }

    /// The fit of a view's items alone, as of a scene that never held anything
    /// else: the geometry of `fitInView` with the content centred.
    fn fresh(view: &RadarView, widget: Rect) -> RadarMapping {
        let b = view.items_bounding_rect();
        RadarMapping::fit_about(&b, &b, widget.shrink(FIT_IN_VIEW_MARGIN), !view.y_inverted)
    }

    /// The widget rect whose `fitInView` margin leaves `widget_rect()` for the content.
    fn outer_rect() -> Rect {
        widget_rect().expand(FIT_IN_VIEW_MARGIN)
    }

    /// silx ImageView after `setImage(128x96)` in a 200x200 radar: the scene
    /// rect still holds the plot's initial 0..100 limits, so the view centres
    /// on (-1,-1,130,102) while the scale fits the items (130 wide).
    #[test]
    fn image_view_scene_places_the_origin_at_3_175() {
        let mut view = RadarView::default();
        view.set_y_inverted(false);
        view.set_data_bounds(0.0, 128.0, 0.0, 96.0);
        view.set_viewport_limits(0.0, 128.0, 0.0, 96.0);

        let s = view.scene_rect;
        assert_eq!(
            (s.left, s.top, s.width, s.height),
            (-1.0, -1.0, 130.0, 102.0)
        );
        let m = view.mapping(widget_rect());
        assert!((m.scale - 196.0 / 130.0).abs() < EPS);
        let o = m.data_to_widget(0.0, 0.0);
        assert_eq!((o.x, o.y), (3.0, 175.0));
    }

    /// The scene rect only grows: shrinking the items leaves it as it was.
    #[test]
    fn scene_rect_never_shrinks() {
        let mut view = RadarView::default();
        view.set_data_bounds(0.0, 128.0, 0.0, 96.0);
        let grown = view.scene_rect;
        view.set_data_bounds(0.0, 10.0, 0.0, 10.0);
        view.set_viewport_limits(0.0, 10.0, 0.0, 10.0);
        assert_eq!(view.scene_rect, grown);
    }

    /// A 1:1 (square) data extent fitted into a square widget maps the extent
    /// to fill the whole widget, with the expected scale.
    #[test]
    fn square_extent_fills_square_widget() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let view = RadarView::new(extent);
        let mapping = fresh(&view, outer_rect());

        // 200 px for the 10 data units and the 1 unit pen margin on each side.
        let s: f64 = 200.0 / 12.0;
        assert!((mapping.scale - s).abs() < EPS);
        let r = mapping.data_rect_to_widget(&extent);
        let o = (100.0 - 5.0 * s).floor();
        assert!((r.min.x as f64 - o).abs() < 1e-4);
        assert!((r.min.y as f64 - o).abs() < 1e-4);
        assert!((r.max.x as f64 - (o + 10.0 * s)).abs() < 1e-4);
        assert!((r.max.y as f64 - (o + 10.0 * s)).abs() < 1e-4);
    }

    /// data → widget → data round-trips exactly for the fit mapping.
    #[test]
    fn fit_leaves_qt_fit_in_view_margin() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let view = RadarView::new(extent);
        let r = fresh(&view, widget_rect()).data_rect_to_widget(&extent);
        let s: f64 = 196.0 / 12.0;
        let o = 2.0 + (98.0 - 5.0 * s).floor();
        assert!((r.min.x as f64 - o).abs() < 1e-4, "{r:?}");
        assert!((r.max.y as f64 - (o + 10.0 * s)).abs() < 1e-4, "{r:?}");
    }

    /// `itemsBoundingRect` includes half of each item's pen width in data units:
    /// the 2 px visible pen adds 1 around the viewport.
    #[test]
    fn fit_bounds_include_the_pen_of_the_visible_rect() {
        let extent = DataRect::new(0.0, 0.0, 128.0, 96.0);
        let view = RadarView::new(extent);
        let m = view.mapping(Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0)));
        // 196 px for the 130 data units of -1..129.
        assert!((m.scale - 196.0 / 130.0).abs() < EPS, "{}", m.scale);
        let r = m.data_rect_to_widget(&extent);
        let o = 2.0 + (98.0 - 64.0 * m.scale).floor();
        assert!((r.min.x as f64 - o).abs() < 1e-4, "{r:?}");
    }

    /// The pens are 2 px wide and centred on corners snapped to whole pixels,
    /// so the blue outline of a 128 x 96 image in a 200 px view covers the
    /// pixels silx inks.
    #[test]
    fn visible_outline_is_centred_on_pixel_corners() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let mut view = RadarView::new(DataRect::new(0.0, 0.0, 128.0, 96.0));
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            view.ui(ui, vec2(200.0, 200.0));
        });
        let outline = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.stroke.color == Color32::BLUE => Some(r.clone()),
                _ => None,
            })
            .unwrap();
        let m = view.mapping(view.rect());
        let want = m.data_rect_to_widget(&view.viewport);
        let snapped = Rect::from_min_max(
            pos2(want.min.x.round(), want.min.y.round()),
            pos2(want.max.x.round(), want.max.y.round()),
        );
        assert_eq!(outline.rect, snapped);
        assert_eq!(outline.stroke_kind, egui::StrokeKind::Middle);
    }

    /// silx draws on the `QGraphicsView` base colour, white.
    #[test]
    fn background_is_painted_white_under_the_data_rect() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let mut view = RadarView::new(DataRect::new(0.0, 0.0, 10.0, 10.0));
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            view.ui(ui, vec2(200.0, 200.0));
        });
        let fills: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill != Color32::TRANSPARENT => Some((r.rect, r.fill)),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 2, "{fills:?}");
        assert_eq!(fills[0], (view.rect(), Color32::WHITE));
        assert_eq!(fills[1].1, Color32::from_rgb(0xD3, 0xD3, 0xD3));
    }

    #[test]
    fn data_widget_data_round_trip() {
        let extent = DataRect::new(-3.0, 7.0, 5.0, 9.0);
        let view = RadarView::new(extent);
        let mapping = view.mapping(widget_rect());

        for &(x, y) in &[(-3.0, 7.0), (2.0, 16.0), (-1.0, 10.5), (-3.0, 16.0)] {
            let px = mapping.data_to_widget(x, y);
            let (bx, by) = mapping.widget_to_data(px);
            assert!((bx - x).abs() < 1e-3, "x round-trip {x} -> {bx}");
            assert!((by - y).abs() < 1e-3, "y round-trip {y} -> {by}");
        }
    }

    /// A viewport equal to the extent fills the mini-box exactly.
    #[test]
    fn viewport_equal_to_extent_fills_box() {
        let extent = DataRect::new(0.0, 0.0, 4.0, 4.0);
        let mut view = RadarView::new(extent);
        view.set_viewport(extent);
        let mapping = view.mapping(widget_rect());

        let data_px = mapping.data_rect_to_widget(&extent);
        let view_px = mapping.data_rect_to_widget(&view.viewport);
        assert!((data_px.min.x - view_px.min.x).abs() < 1e-4);
        assert!((data_px.min.y - view_px.min.y).abs() < 1e-4);
        assert!((data_px.max.x - view_px.max.x).abs() < 1e-4);
        assert!((data_px.max.y - view_px.max.y).abs() < 1e-4);
    }

    /// A non-matching (wide) extent is centered vertically in a square widget:
    /// the fit scale is driven by the wider axis, leaving symmetric top/bottom
    /// padding.
    #[test]
    fn aspect_fit_centers_non_matching_extent() {
        // 20 × 10 data plus the pen margin is 22 × 12 into 200×200.
        let extent = DataRect::new(0.0, 0.0, 20.0, 10.0);
        let view = RadarView::new(extent);
        let mapping = fresh(&view, outer_rect());

        let s = 200.0 / 22.0;
        assert!((mapping.scale - s).abs() < EPS);
        let r = mapping.data_rect_to_widget(&extent);
        let (ox, oy) = ((100.0 - 10.0 * s).floor(), (100.0 - 5.0 * s).floor());
        assert!((r.min.x as f64 - ox).abs() < 1e-4);
        assert!((r.max.x as f64 - (ox + 20.0 * s)).abs() < 1e-4);
        assert!((r.min.y as f64 - oy).abs() < 1e-4);
        assert!((r.max.y as f64 - (oy + 10.0 * s)).abs() < 1e-4);
    }

    /// A tall extent (taller than wide) into a square widget is centered
    /// horizontally.
    #[test]
    fn aspect_fit_centers_tall_extent() {
        // 10 × 20 data plus the pen margin is 12 × 22 into 200×200.
        let extent = DataRect::new(0.0, 0.0, 10.0, 20.0);
        let view = RadarView::new(extent);
        let mapping = fresh(&view, outer_rect());

        let s = 200.0 / 22.0;
        assert!((mapping.scale - s).abs() < EPS);
        let r = mapping.data_rect_to_widget(&extent);
        let (ox, oy) = ((100.0 - 5.0 * s).floor(), (100.0 - 10.0 * s).floor());
        assert!((r.min.y as f64 - oy).abs() < 1e-4);
        assert!((r.max.y as f64 - (oy + 20.0 * s)).abs() < 1e-4);
        assert!((r.min.x as f64 - ox).abs() < 1e-4);
        assert!((r.max.x as f64 - (ox + 10.0 * s)).abs() < 1e-4);
    }

    /// Dragging the viewport past the left/top edge clamps it to the data
    /// extent's minimum corner.
    #[test]
    fn clamp_past_min_edge() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        // Viewport 2×2 dragged well past the top-left corner.
        let moved = DataRect::new(-5.0, -3.0, 2.0, 2.0);
        let clamped = clamp_viewport(moved, &extent);
        assert!((clamped.left - 0.0).abs() < EPS);
        assert!((clamped.top - 0.0).abs() < EPS);
        assert!((clamped.width - 2.0).abs() < EPS);
        assert!((clamped.height - 2.0).abs() < EPS);
    }

    /// Dragging the viewport past the right/bottom edge clamps it so its far
    /// edge sits on the extent's maximum corner.
    #[test]
    fn clamp_past_max_edge() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let moved = DataRect::new(20.0, 15.0, 2.0, 2.0);
        let clamped = clamp_viewport(moved, &extent);
        // left clamped to xMax - width = 10 - 2 = 8; top to 8.
        assert!((clamped.left - 8.0).abs() < EPS);
        assert!((clamped.top - 8.0).abs() < EPS);
    }

    /// A viewport that fits inside the extent and is already in-bounds is left
    /// unchanged by the clamp.
    #[test]
    fn clamp_in_bounds_is_identity() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let v = DataRect::new(3.0, 4.0, 2.0, 2.0);
        let clamped = clamp_viewport(v, &extent);
        assert_eq!(clamped, v);
    }

    /// A viewport *larger* than the extent is clamped so the data stays inside
    /// the viewport: the reversed-bounds branch keeps the extent enclosed.
    #[test]
    fn clamp_viewport_larger_than_extent() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        // Viewport 20×20 (wider than the 10×10 extent).
        // Reversed range per axis: [xMax - size, xMin] = [10 - 20, 0] = [-10, 0].
        // Far below the range → clamp toward xMax - size = -10.
        let below = DataRect::new(-50.0, -50.0, 20.0, 20.0);
        let c1 = clamp_viewport(below, &extent);
        assert!((c1.left - (-10.0)).abs() < EPS);
        assert!((c1.top - (-10.0)).abs() < EPS);

        // Above the range (pos > xMin = 0) → clamp toward xMin = 0.
        let above = DataRect::new(5.0, 5.0, 20.0, 20.0);
        let c2 = clamp_viewport(above, &extent);
        assert!((c2.left - 0.0).abs() < EPS);
        assert!((c2.top - 0.0).abs() < EPS);

        // In the reversed range [-10, 0] → unchanged.
        let inside = DataRect::new(-5.0, -2.0, 20.0, 20.0);
        let c3 = clamp_viewport(inside, &extent);
        assert!((c3.left - (-5.0)).abs() < EPS);
        assert!((c3.top - (-2.0)).abs() < EPS);
    }

    /// `clamp_viewport` never resizes the viewport, only its position moves.
    #[test]
    fn clamp_preserves_size() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        for moved in [
            DataRect::new(-5.0, -5.0, 3.0, 4.0),
            DataRect::new(50.0, 50.0, 3.0, 4.0),
            DataRect::new(-50.0, -50.0, 30.0, 40.0),
        ] {
            let c = clamp_viewport(moved, &extent);
            assert!((c.width - moved.width).abs() < EPS);
            assert!((c.height - moved.height).abs() < EPS);
        }
    }

    /// Hit-testing: a point inside the viewport pixel rect is detected, one
    /// outside is not.
    #[test]
    fn point_in_rect_hit_test() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let mut view = RadarView::new(extent);
        view.set_viewport(DataRect::new(2.0, 2.0, 4.0, 4.0));
        let mapping = view.mapping(widget_rect());
        let view_px = mapping.data_rect_to_widget(&view.viewport);

        let center = mapping.data_to_widget(4.0, 4.0);
        assert!(point_in_rect(view_px, center));

        let corner_outside = mapping.data_to_widget(0.5, 0.5);
        assert!(!point_in_rect(view_px, corner_outside));
    }

    /// `from_bounds` normalizes reversed endpoints into non-negative extents.
    #[test]
    fn from_bounds_normalizes_reversed() {
        let r = DataRect::from_bounds(7.0, -3.0, 16.0, 7.0);
        assert!((r.left - (-3.0)).abs() < EPS);
        assert!((r.top - 7.0).abs() < EPS);
        assert!((r.width - 10.0).abs() < EPS);
        assert!((r.height - 9.0).abs() < EPS);
    }

    /// `limits` returns the `(x_min, x_max, y_min, y_max)` tuple silx forwards
    /// to `setLimits`.
    #[test]
    fn limits_matches_setlimits_order() {
        let r = DataRect::new(2.0, 3.0, 4.0, 5.0);
        assert_eq!(r.limits(), (2.0, 6.0, 3.0, 8.0));
    }

    /// `union` covers both rects, matching `itemsBoundingRect`.
    #[test]
    fn union_covers_both() {
        let a = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let b = DataRect::new(-5.0, 5.0, 20.0, 3.0);
        let u = a.union(&b);
        assert!((u.left - (-5.0)).abs() < EPS);
        assert!((u.top - 0.0).abs() < EPS);
        assert!((u.right() - 15.0).abs() < EPS);
        assert!((u.bottom() - 10.0).abs() < EPS);
    }

    /// A degenerate (zero-area) extent falls back to a unit scale rather than
    /// producing a non-finite mapping.
    #[test]
    fn degenerate_extent_falls_back_to_unit_scale() {
        let extent = DataRect::new(0.0, 0.0, 0.0, 0.0);
        let mapping = RadarMapping::fit(&extent, widget_rect());
        assert!(mapping.scale.is_finite());
        assert!(mapping.scale > 0.0);
        assert!((mapping.scale - 1.0).abs() < EPS);
    }

    /// silx `_updateYAxisInverted` (RadarView.py:272-283): a plot whose Y axis
    /// is not inverted has Y going up, so the radar view is flipped
    /// (`scale(1, -1)`); the data rect 0..10 then has y = 0 at the bottom.
    #[test]
    fn y_up_plot_flips_the_radar_vertically() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let mut view = RadarView::new(extent);
        let s: f64 = 200.0 / 12.0;
        let o = (100.0 - 5.0 * s).floor();

        // Default (no plot connected): y grows downward.
        let m = fresh(&view, outer_rect());
        assert!((m.data_to_widget(0.0, 0.0).y as f64 - o).abs() < 1e-4);
        assert!((m.data_to_widget(0.0, 10.0).y as f64 - (o + 10.0 * s)).abs() < 1e-4);

        view.set_y_inverted(false);
        let m = fresh(&view, outer_rect());
        let f = (100.0 + 5.0 * s).floor();
        assert!((m.data_to_widget(0.0, 0.0).y as f64 - f).abs() < 1e-4);
        assert!((m.data_to_widget(0.0, 10.0).y as f64 - (f - 10.0 * s)).abs() < 1e-4);
        // x is untouched and the mapping stays invertible.
        assert!((m.data_to_widget(10.0, 0.0).x as f64 - (o + 10.0 * s)).abs() < 1e-4);
        let (x, y) = m.widget_to_data(m.data_to_widget(3.0, 4.0));
        assert!((x - 3.0).abs() < 1e-3 && (y - 4.0).abs() < 1e-3);
        let r = m.data_rect_to_widget(&DataRect::new(2.0, 2.0, 4.0, 4.0));
        assert!((r.min.y as f64 - (f - 6.0 * s)).abs() < 1e-4);
        assert!((r.max.y as f64 - (f - 2.0 * s)).abs() < 1e-4);
    }

    /// silx `setPlotWidget` (RadarView.py:276-299): the radar takes the data
    /// extent, the visible rect, the active image / scatter / curve bounds and
    /// the Y inversion from the plot, with nothing set by the host.
    #[test]
    fn follow_plot_takes_extent_viewport_active_bounds_and_inversion() {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let mut plot = crate::widget::high_level::PlotWidget::new(&rs, 0);
        let image = plot.add_image(
            4,
            2,
            &[0.0; 8],
            crate::core::colormap::Colormap::viridis(0.0, 1.0),
        );
        let curve = plot.add_curve(&[1.0, 2.0, 3.0], &[10.0, 20.0, 30.0], Color32::RED);
        plot.set_active_image(Some(image));
        plot.set_active_curve(Some(curve));
        plot.set_limits(0.0, 2.0, 5.0, 15.0, None);
        plot.set_y_inverted(true);

        let mut view = RadarView::default();
        view.follow_plot(&plot);
        assert_eq!(view.data_extent, DataRect::from_bounds(0.0, 4.0, 0.0, 30.0));
        assert_eq!(view.viewport, DataRect::from_bounds(0.0, 2.0, 5.0, 15.0));
        assert_eq!(
            view.active_item_bounds(RadarActiveItem::Image),
            Some(DataRect::from_bounds(0.0, 4.0, 0.0, 2.0))
        );
        assert_eq!(
            view.active_item_bounds(RadarActiveItem::Curve),
            Some(DataRect::from_bounds(1.0, 3.0, 10.0, 30.0))
        );
        assert_eq!(view.active_item_bounds(RadarActiveItem::Scatter), None);
        assert!(view.is_y_inverted());

        plot.set_y_inverted(false);
        plot.set_active_curve(None);
        view.follow_plot(&plot);
        assert!(!view.is_y_inverted());
    }

    /// silx `_ACTIVEDATA_PEN` is black (RadarView.py:155) and
    /// `setActiveItemColor` recolors the three active-item outlines. Checked
    /// on the outlines the view actually draws.
    #[test]
    fn active_item_outlines_are_drawn_in_the_active_item_color() {
        use crate::test_util::HeadlessRun;
        let outline_colors = |view: &mut RadarView| {
            let ctx = egui::Context::default();
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                view.ui(ui, vec2(200.0, 200.0));
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.stroke.width == 2.0 => Some(r.stroke.color),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut view = RadarView::default();
        view.set_data_bounds(0.0, 100.0, 0.0, 100.0);
        view.set_viewport(DataRect::new(0.0, 0.0, 50.0, 50.0));
        for (item, r) in [
            (
                RadarActiveItem::Image,
                DataRect::new(0.0, 0.0, 100.0, 100.0),
            ),
            (
                RadarActiveItem::Scatter,
                DataRect::new(10.0, 10.0, 20.0, 20.0),
            ),
            (
                RadarActiveItem::Curve,
                DataRect::new(30.0, 30.0, 20.0, 20.0),
            ),
        ] {
            view.set_active_item_bounds(item, Some(r));
        }
        // Three active outlines plus the viewport outline.
        let before = outline_colors(&mut view);
        assert_eq!(before.iter().filter(|c| **c == Color32::BLACK).count(), 3);
        view.set_active_item_color(Color32::RED);
        let after = outline_colors(&mut view);
        assert_eq!(after.iter().filter(|c| **c == Color32::RED).count(), 3);
        assert_eq!(after.iter().filter(|c| **c == Color32::BLACK).count(), 0);
    }

    /// silx moves the visible rect as a `QGraphicsItem`: only a press on it
    /// grabs it, and it then follows the pointer from where it was grabbed, so
    /// a clamped overshoot does not accumulate.
    #[test]
    fn dragging_grabs_the_visible_rect_and_follows_the_pointer() {
        use std::{cell::RefCell, rc::Rc};
        let state = Rc::new(RefCell::new((RadarView::default(), Rect::NOTHING)));
        {
            let mut s = state.borrow_mut();
            s.0.set_data_bounds(0.0, 100.0, 0.0, 100.0);
            s.0.set_viewport(DataRect::new(0.0, 0.0, 50.0, 50.0));
        }
        let shared = state.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(300.0, 300.0))
            .build_ui(move |ui| {
                let mut s = shared.borrow_mut();
                let r = s.0.ui(ui, vec2(200.0, 200.0));
                s.1 = r.response.rect;
            });
        h.run();
        let at = |x: f64, y: f64| {
            let s = state.borrow();
            let m = s.0.mapping(s.1);
            m.data_to_widget(x, y)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let drag = |h: &mut egui_kittest::Harness<'_>, from: Pos2, path: &[Pos2]| {
            h.hover_at(from);
            h.step();
            h.event(button(from, true));
            h.step();
            for p in path {
                h.hover_at(*p);
                h.step();
            }
            h.event(button(*path.last().unwrap(), false));
            h.step();
        };

        // A press outside the visible rect moves nothing.
        drag(&mut h, at(75.0, 75.0), &[at(80.0, 80.0), at(90.0, 90.0)]);
        assert_eq!(state.borrow().0.viewport.left, 0.0);

        // Grab at (10, 10), overshoot far right, come back to x = 40: the rect
        // is 40 - 10 = 30 from the left, not pulled back by the overshoot.
        drag(
            &mut h,
            at(10.0, 10.0),
            &[at(30.0, 10.0), at(150.0, 10.0), at(40.0, 10.0)],
        );
        let left = state.borrow().0.viewport.left;
        assert!((left - 30.0).abs() < 1.0, "left = {left}");
    }

    /// silx `_DraggableRectItem.hoverEnterEvent` shows an open hand over the
    /// visible rect and restores the cursor when leaving it.
    #[test]
    fn hovering_the_visible_rect_shows_the_open_hand_cursor() {
        use crate::test_util::HeadlessRun;
        let mut view = RadarView::default();
        view.set_data_bounds(0.0, 100.0, 0.0, 100.0);
        view.set_viewport(DataRect::new(0.0, 0.0, 50.0, 50.0));
        let ctx = egui::Context::default();
        let origin = std::cell::Cell::new(Pos2::ZERO);
        let mut frame = |pointer: Option<Pos2>| {
            let mut raw = egui::RawInput::default();
            raw.events.extend(pointer.map(egui::Event::PointerMoved));
            ctx.run_headless(raw, |ui| {
                origin.set(view.ui(ui, vec2(200.0, 200.0)).response.rect.min);
            })
            .platform_output
            .cursor_icon
        };
        frame(None);
        let inside = origin.get() + vec2(20.0, 20.0);
        let outside = origin.get() + vec2(150.0, 150.0);
        frame(Some(inside));
        assert_eq!(frame(None), egui::CursorIcon::Grab);
        frame(Some(outside));
        assert_eq!(frame(None), egui::CursorIcon::Default);
    }

    /// A pointer position in data coordinates, with a button going down or up.
    type RadarInput = Option<((f64, f64), Option<(egui::PointerButton, bool)>)>;
    /// The cursor and the dragged limits of one frame.
    type RadarFrame = (egui::CursorIcon, Option<(f64, f64, f64, f64)>);

    /// A 200x200 radar over data `0..100` x `0..height` with the visible rect at
    /// `0..side` square, run headless: each call is one frame.
    fn headless_radar(height: f64, side: f64) -> impl FnMut(RadarInput) -> RadarFrame {
        let mut view = RadarView::default();
        view.set_data_bounds(0.0, 100.0, 0.0, height);
        view.set_viewport(DataRect::new(0.0, 0.0, side, side));
        headless(view)
    }

    /// `view` as a 200x200 widget run headless: each call is one frame.
    fn headless(mut view: RadarView) -> impl FnMut(RadarInput) -> RadarFrame {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let mut run = move |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut dragged = None;
            let cursor = ctx
                .run_headless(raw, |ui| {
                    dragged = view.ui(ui, vec2(200.0, 200.0)).dragged_limits;
                })
                .platform_output
                .cursor_icon;
            (cursor, dragged, view.mapping(view.rect()))
        };
        let mut mapping = run(Vec::new()).2;
        move |input| {
            let events = input.map_or_else(Vec::new, |((x, y), button)| {
                let pos = mapping.data_to_widget(x, y);
                let mut events = vec![egui::Event::PointerMoved(pos)];
                events.extend(button.map(|(button, pressed)| egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Default::default(),
                }));
                events
            });
            let (cursor, dragged, next) = run(events);
            mapping = next;
            (cursor, dragged)
        }
    }

    /// A movable `QGraphicsItem` moves with the left button only.
    #[test]
    fn only_the_primary_button_drags_the_visible_rect() {
        use egui::PointerButton::{Middle, Primary, Secondary};
        for (button, moves) in [(Primary, true), (Secondary, false), (Middle, false)] {
            let mut frame = headless_radar(100.0, 50.0);
            frame(Some(((10.0, 10.0), None)));
            frame(Some(((10.0, 10.0), Some((button, true)))));
            let dragged = frame(Some(((40.0, 10.0), None))).1;
            assert_eq!(dragged.is_some(), moves, "{button:?}");
        }
    }

    /// silx's constraint rect is (0, 0, 0, 0) until `setDataRect`, so only
    /// the origin is kept inside the visible rect.
    #[test]
    fn a_drag_before_any_data_rect_is_held_to_the_origin() {
        let primary = egui::PointerButton::Primary;
        let mut view = RadarView::default();
        view.set_viewport(DataRect::new(0.0, 0.0, 50.0, 50.0));
        let mut frame = headless(view);
        frame(Some(((49.0, 25.0), None)));
        frame(Some(((49.0, 25.0), Some((primary, true)))));
        let (x0, x1, ..) = frame(Some(((-8.0, 25.0), None))).1.expect("dragged");
        assert_eq!((x0, x1), (-50.0, 0.0));
    }

    /// The shape of silx's rect item includes its 2-wide pen, one data unit
    /// around the rect.
    #[test]
    fn the_visible_rect_is_grabbed_by_its_pen_too() {
        let mut frame = headless_radar(100.0, 50.0);
        frame(Some(((50.8, 25.0), None)));
        assert_eq!(frame(None).0, egui::CursorIcon::Grab);
        frame(Some(((52.0, 25.0), None)));
        assert_eq!(frame(None).0, egui::CursorIcon::Default);
    }

    /// Qt sends no hover leave to the item holding the mouse, so the open
    /// hand stays when the clamped rect falls behind the pointer.
    #[test]
    fn the_open_hand_stays_while_the_rect_is_held() {
        let primary = egui::PointerButton::Primary;
        let mut frame = headless_radar(40.0, 20.0);
        frame(Some(((10.0, 10.0), None)));
        frame(Some(((10.0, 10.0), Some((primary, true)))));
        frame(Some(((10.0, 60.0), None)));
        assert_eq!(frame(None).0, egui::CursorIcon::Grab);
        frame(Some(((10.0, 60.0), Some((primary, false)))));
        assert_eq!(frame(None).0, egui::CursorIcon::Default);
    }

    /// silx `_TOOLTIP`.
    #[test]
    fn hovering_the_radar_explains_its_contours() {
        use egui_kittest::kittest::Queryable;
        let mut view = RadarView::default();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(300.0, 300.0))
            .build_ui(move |ui| {
                view.ui(ui, vec2(200.0, 200.0));
            });
        h.run();
        h.hover_at(pos2(100.0, 100.0));
        h.run();
        h.get_by_role_and_label(
            egui::accesskit::Role::Label,
            "Radar View:\nBlue contour: Visible area\nGray area: The image",
        );
    }

    /// An active-item rect is a scene item, shown or not: `itemsBoundingRect`
    /// (what `fitInView` fits) covers it, and `__updateItem` hides it without
    /// moving it.
    #[test]
    fn active_item_rects_stay_in_the_fitted_bounds_when_hidden() {
        let extent = DataRect::new(0.0, 0.0, 10.0, 10.0);
        let mut view = RadarView::new(extent);
        assert!((view.mapping(outer_rect()).scale - 200.0 / 12.0).abs() < EPS);

        view.set_active_item_bounds(
            RadarActiveItem::Curve,
            Some(DataRect::new(0.0, 0.0, 20.0, 5.0)),
        );
        assert!((view.mapping(outer_rect()).scale - 200.0 / 22.0).abs() < EPS);

        view.set_active_item_bounds(RadarActiveItem::Curve, None);
        assert_eq!(view.active_item_bounds(RadarActiveItem::Curve), None);
        assert!((view.mapping(outer_rect()).scale - 200.0 / 22.0).abs() < EPS);
    }

    /// silx creates the three rects at `(0, 0, 1, 1)`, so data away from the
    /// origin is fitted together with it.
    #[test]
    fn never_shown_active_item_rects_hold_the_origin_in_the_fit() {
        let view = RadarView::new(DataRect::new(100.0, 100.0, 10.0, 10.0));
        assert!((view.mapping(outer_rect()).scale - 200.0 / 112.0).abs() < EPS);
    }
}
