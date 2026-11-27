//! [`ScalarFieldView`] — an interactive 3D scalar-field view inside an egui `Ui`.
//!
//! Port of silx `silx.gui.plot3d.ScalarFieldView.ScalarFieldView`: a 3D scene
//! that owns a single [`ScalarField3D`] data group (iso-surfaces + one cut
//! plane) and renders it through a [`SceneWidget`]. It is the plot3d analogue of
//! the 2D [`crate::widget::high_level::ImageView`] — a thin, opinionated wrapper
//! that wires one data item into the generic scene widget and frames the camera
//! to the volume.
//!
//! Faithful behaviours carried over from silx `ScalarFieldView`:
//!
//! - **`setData`** stores the field, updates the scene bounds to the volume box,
//!   and re-frames the camera (`centerScene`) **only the first time** data is set
//!   (`if not wasData: self.centerScene()`, `ScalarFieldView.py`). Subsequent
//!   `set_data` calls update the data and bounds but keep the user's viewpoint.
//! - **`addIsosurface` / `removeIsosurface` / `clearIsosurfaces`** manage the
//!   field's iso-surfaces; **`getCutPlanes()`** exposes the single cut plane
//!   (here via [`ScalarFieldView::field_mut`]).
//!
//! Edits made through [`field_mut`](ScalarFieldView::field_mut) reach the GPU,
//! picks and snapshots on their next use; nothing needs to be rebuilt by hand.

use egui::{Color32, Response, Ui};
use egui_wgpu::RenderState;

use crate::core::colormap::Colormap;
use crate::core::scene3d::interaction::unproject_window;
use crate::core::scene3d::mat4::Vec3;
use crate::core::scene3d::pick::picking_segment;
use crate::render::gpu_scene3d::{ImageInterpolation, Scene3dId};
use crate::render::scene3d_items::{CutPlane, Isosurface, ScalarField3D, SelectedRegion};
use crate::render::scene3d_tree::ItemId;
use crate::widget::scene_position_info::PositionReading;
use crate::widget::scene_widget::{SceneInteractiveMode, ScenePickKind, SceneWidget};

/// The data sliced by the cut plane (silx `_CutPlaneImage`,
/// `ScalarFieldView.py:711-840`): an un-interpolated slice with the plane
/// normal towards the point of view.
#[derive(Clone, Debug, PartialEq)]
pub struct CutPlaneImage {
    /// Whether a slice is defined: data present, plane normal along an axis
    /// and plane inside the data.
    pub is_valid: bool,
    /// Row-major slice, `rows * columns` samples.
    pub data: Vec<f32>,
    /// `(rows, columns)` of `data`.
    pub shape: (usize, usize),
    /// Array index of the slice along the normal axis.
    pub index: usize,
    pub x_label: String,
    pub y_label: String,
    pub normal_label: String,
    /// `(sx, sy)` of the image axes; NaN when a transform matrix is set.
    pub scale: (f32, f32),
    /// `(ox, oy)` of the image axes; NaN when a transform matrix is set.
    pub translation: (f32, f32),
    /// Position along the normal axis in data coordinates; NaN when a
    /// transform matrix is set.
    pub position: f32,
}

/// The result of picking a [`ScalarFieldView`] at a screen position: the nearest
/// hit's world-space position and the field value sampled there (`None` when the
/// hit lies outside the volume box). Port of the data silx
/// `PositionInfoWidget.pick` reads from a `PickingResult` (scene position + data
/// value).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldPick {
    /// World-space position of the nearest hit.
    pub position: Vec3,
    /// Field value at the hit, sampled through the cut plane's interpolation, or
    /// `None` if the position is outside the field box.
    pub value: Option<f32>,
    /// Which item the ray hit — silx `PositionInfoWidget`'s Item field shows the
    /// picked item's `getLabel()` (`PositionInfoWidget.py:201`), the item's class
    /// name by default. For a scalar-field view that is either an iso-surface or
    /// the cut plane.
    pub item: FieldPickItem,
}

/// The item a [`FieldPick`] landed on. A [`ScalarFieldView`]'s scene holds only
/// iso-surfaces and the single cut plane, so the picked item is one of these two;
/// its [`label`](FieldPickItem::label) is the silx class name shown in the
/// PositionInfoWidget Item field (silx `Item3D` default label = class name,
/// `items/core.py:99`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldPickItem {
    /// An iso-surface hit (silx `volume.Isosurface`).
    Isosurface,
    /// The cut plane (silx `volume.CutPlane`).
    CutPlane,
}

impl FieldPickItem {
    /// The item's silx label — its class name (`items/core.py:99`,
    /// `str(self.__class__.__name__)`; neither `volume.Isosurface` nor
    /// `volume.CutPlane` overrides it, so no index is appended).
    pub fn label(self) -> &'static str {
        match self {
            FieldPickItem::Isosurface => "Isosurface",
            FieldPickItem::CutPlane => "CutPlane",
        }
    }
}

/// An interactive 3D view of one [`ScalarField3D`] (iso-surfaces + a cut plane).
///
/// Construct with [`ScalarFieldView::new`], push data with
/// [`set_data`](ScalarFieldView::set_data), add iso-surfaces / configure the cut
/// plane, then call [`show`](ScalarFieldView::show) each frame.
pub struct ScalarFieldView {
    scene: SceneWidget,
    /// The field's node in the scene tree (silx: the volume item of the
    /// data group).
    field_id: ItemId,
    /// The field's cut-plane child node (silx `getCutPlanes()[0]`).
    cut_plane_id: ItemId,
    /// Whether data has ever been set — drives the silx `centerScene`-once
    /// behaviour (re-frame the camera on the first `set_data` only).
    had_data: bool,
    /// The cut plane's point when the running pan-plane drag began.
    plane_pan_origin: Option<Vec3>,
    /// The cut plane was visible at the last [`Self::show`] (silx
    /// `_planeVisibilityChanged` acts on changes only).
    plane_was_visible: bool,
    /// silx `_foregroundColor`: text, ticks and the plane stroke outside plane mode.
    foreground: Color32,
    /// silx `_highlightColor`: the plane stroke in plane mode, else the box.
    highlight: Color32,
    render_state: RenderState,
}

impl ScalarFieldView {
    /// Create a scalar-field view bound to `id`, installing the 3D GPU resources
    /// into `render_state` if needed. Starts empty (no data, no iso-surfaces,
    /// hidden cut plane).
    pub fn new(render_state: &RenderState, id: Scene3dId) -> Self {
        let mut scene = SceneWidget::new(render_state, id);
        // silx ScalarFieldView turns the specular highlight on:
        // `viewport.light.shininess = 32` (ScalarFieldView.py:928); the plain
        // SceneWidget keeps the DirectionalLight default of 0 (off).
        scene.set_light_shininess(32.0);
        scene.set_plane_pan_tooltip("Pan the cutting plane. Press Ctrl to rotate the scene.");
        // silx `ScalarFieldView` cut plane is the scene primitive, which
        // interpolates linearly; the standalone item starts nearest.
        let field_id = scene.add_item(ScalarField3D::new());
        let cut_plane_id = scene
            .tree()
            .children(field_id)
            .into_iter()
            .find(|&c| scene.tree().item::<CutPlane>(c).is_some())
            .expect("a scalar field comes with its cut plane");
        let mut view = ScalarFieldView {
            scene,
            field_id,
            cut_plane_id,
            had_data: false,
            plane_pan_origin: None,
            plane_was_visible: false,
            foreground: Color32::WHITE,
            highlight: Color32::from_rgb(179, 179, 0),
            render_state: render_state.clone(),
        };
        view.cut_plane_mut()
            .set_interpolation(ImageInterpolation::Linear);
        view.update_colors();
        view
    }

    /// silx `ScalarFieldView._updateColors`: in plane mode the plane stroke is
    /// the highlight colour and the box the foreground colour; otherwise the
    /// two swap.
    fn update_colors(&mut self) {
        let (stroke, box_color) = if self.scene.interactive_mode() == SceneInteractiveMode::PanPlane
        {
            (self.highlight, self.foreground)
        } else {
            (self.foreground, self.highlight)
        };
        let rs = self.render_state.clone();
        self.scene.set_text_color(&rs, self.foreground);
        self.scene.set_foreground_color(&rs, box_color);
        self.cut_plane_mut().set_stroke_color(stroke);
        let foreground = self.foreground;
        self.field_mut().set_selection_color(foreground);
    }

    /// Set the interactive mode (see [`SceneWidget::set_interactive_mode`]) and
    /// recolour the box and plane stroke for it.
    pub fn set_interactive_mode(&mut self, mode: SceneInteractiveMode) {
        self.scene.set_interactive_mode(mode);
        self.update_colors();
    }

    /// The foreground colour (silx `getForegroundColor`).
    pub fn foreground_color(&self) -> Color32 {
        self.foreground
    }

    /// The highlight colour (silx `getHighlightColor`).
    pub fn highlight_color(&self) -> Color32 {
        self.highlight
    }

    /// Set the foreground colour (silx `setForegroundColor`).
    pub fn set_foreground_color(&mut self, color: Color32) {
        self.foreground = color;
        self.update_colors();
    }

    /// Set the highlight colour (silx `setHighlightColor`).
    pub fn set_highlight_color(&mut self, color: Color32) {
        self.highlight = color;
        self.update_colors();
    }

    /// Set the 3D scalar field, `data` row-major as `(depth, height, width)` with
    /// `width` contiguous (see [`ScalarField3D::set_data`]). Returns `false`
    /// (leaving the view unchanged) when the data is inconsistent or any
    /// dimension is `< 2`.
    ///
    /// On the **first** successful call the camera is framed to the volume box
    /// (silx `centerScene`); later calls update the data and bounds but keep the
    /// current viewpoint. Either way the scene geometry (iso-surfaces + cut
    /// plane) is rebuilt and re-uploaded.
    pub fn set_data(
        &mut self,
        render_state: &RenderState,
        data: &[f32],
        depth: usize,
        height: usize,
        width: usize,
    ) -> bool {
        let first = !self.had_data;
        if !self.field_mut().set_data(data, depth, height, width) {
            return false;
        }
        self.had_data = true;
        self.scene.tree_mut().sync_children();
        if let Some(bounds) = self.field().bounds() {
            if first {
                self.scene.set_bounds(render_state, bounds);
            } else {
                self.scene.set_bounds_keep_view(render_state, bounds);
            }
        }
        true
    }

    /// Remove the data (silx `setData(None)`): the field empties, the scene
    /// returns to its default unit bounds with the viewpoint reset, and the
    /// next [`set_data`](Self::set_data) frames the camera again.
    pub fn clear_data(&mut self, render_state: &RenderState) {
        self.field_mut().clear_data();
        // Iso-surfaces re-read the (now empty) data.
        self.scene.tree_mut().sync_children();
        self.had_data = false;
        self.scene
            .set_bounds(render_state, (Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0)));
    }

    /// Show or hide the axes labels, grid and bounding box (silx
    /// `setBoundingBoxVisible`). The cut-plane stroke is a child of the same
    /// node in silx, so it goes with them.
    pub fn set_bounding_box_visible(&mut self, render_state: &RenderState, visible: bool) {
        self.scene.set_box_visible(render_state, visible);
        self.cut_plane_mut().set_stroke_visible(visible);
    }

    /// The render state the view was built with.
    pub(crate) fn render_state(&self) -> RenderState {
        self.render_state.clone()
    }

    /// Whether the bounding box is shown (silx `isBoundingBoxVisible`).
    pub fn is_bounding_box_visible(&self) -> bool {
        self.scene.box_visible()
    }

    /// Select a box of the data by array-index ranges (silx
    /// `setSelectedRegion`); see [`ScalarField3D::set_selected_region`].
    pub fn set_selected_region(
        &mut self,
        z: Option<(i64, i64)>,
        y: Option<(i64, i64)>,
        x: Option<(i64, i64)>,
    ) -> bool {
        self.field_mut().set_selected_region(z, y, x)
    }

    /// The selected region, if any (silx `getSelectedRegion`).
    pub fn selected_region(&self) -> Option<SelectedRegion> {
        self.field().selected_region()
    }

    /// The data slice under the cut plane (silx `CutPlane.getImageData`).
    pub fn cut_plane_image(&self) -> CutPlaneImage {
        let mut image = CutPlaneImage {
            is_valid: false,
            data: Vec::new(),
            shape: (0, 0),
            index: 0,
            x_label: String::new(),
            y_label: String::new(),
            normal_label: String::new(),
            scale: (f32::NAN, f32::NAN),
            translation: (f32::NAN, f32::NAN),
            position: f32::NAN,
        };
        let field = self.field();
        if field.is_empty() {
            return image;
        }
        let (depth, height, width) = field.dimensions();
        let data = field.data();
        let plane = self.cut_plane().plane();
        let (normal, point) = (plane.normal(), plane.point());
        let along = |axis: Vec3| {
            let c = normal.cross(axis);
            c.length() < 0.0017
        };
        // (axis of the normal, image x axis, image y axis) as 0=x, 1=y, 2=z.
        let (n_axis, x_axis, y_axis) = if along(Vec3::new(1.0, 0.0, 0.0)) {
            (0, 1, 2)
        } else if along(Vec3::new(0.0, 1.0, 0.0)) {
            (1, 2, 0)
        } else if along(Vec3::new(0.0, 0.0, 1.0)) {
            (2, 0, 1)
        } else {
            return image;
        };
        let extent = [width, height, depth];
        let p = point.to_array()[n_axis];
        if !(0.0..=extent[n_axis] as f32).contains(&p) {
            return image;
        }
        let index = (p as usize).min(extent[n_axis] - 1);
        let at = |x: usize, y: usize, z: usize| data[(z * height + y) * width + x];
        let (rows, cols) = (extent[y_axis], extent[x_axis]);
        let mut slice = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for c in 0..cols {
                let mut xyz = [0usize; 3];
                xyz[n_axis] = index;
                xyz[x_axis] = c;
                xyz[y_axis] = r;
                slice.push(at(xyz[0], xyz[1], xyz[2]));
            }
        }
        image.is_valid = true;
        image.data = slice;
        image.shape = (rows, cols);
        image.index = index;
        // Extra information only without a transform matrix (it would be
        // meaningless otherwise).
        if self.transform_matrix() == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            let (lx, ly, lz) = self.scene.axes_labels();
            let labels = [lx, ly, lz];
            image.x_label = labels[x_axis].to_owned();
            image.y_label = labels[y_axis].to_owned();
            image.normal_label = labels[n_axis].to_owned();
            let scale = self.scale().to_array();
            let translation = self.translation().to_array();
            image.scale = (scale[x_axis], scale[y_axis]);
            image.translation = (translation[x_axis], translation[y_axis]);
            image.position = index as f32 * scale[n_axis] + translation[n_axis];
        }
        image
    }

    /// Save the view state (silx `saveConfig`, `ScalarFieldView.py:930-969`):
    /// the iso-surfaces' colour, level and visibility, and the background,
    /// foreground and highlight colours, in silx's `QDataStream` layout
    /// (big-endian, NUL-terminated length-prefixed tags), so Qt-saved files
    /// load here and the reverse. Auto-level functions are not saved.
    pub fn save_config(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        write_tag(out, "<ScalarFieldView>")?;
        let isos = self.isosurfaces();
        if !isos.is_empty() {
            write_tag(out, &format!("<IsoSurfaces nIso={}>", isos.len()))?;
            for (i, iso) in isos.iter().enumerate() {
                write_color(out, iso.color())?;
                out.write_all(&f64::from(iso.level()).to_be_bytes())?;
                out.write_all(&[u8::from(self.isosurface_visible(i))])?;
            }
            write_tag(out, "</IsoSurfaces>")?;
        }
        write_tag(out, "<Style>")?;
        write_color(out, self.scene.background())?;
        write_color(out, self.foreground)?;
        write_color(out, self.highlight)?;
        write_tag(out, "</Style>")?;
        write_tag(out, "</ScalarFieldView>")
    }

    /// Load a state written by [`save_config`](Self::save_config) (silx
    /// `loadConfig`, `ScalarFieldView.py:971-1062`). A malformed stream is an
    /// `InvalidData` error; entries applied before the error stay applied,
    /// as in silx.
    pub fn load_config(&mut self, input: &mut impl std::io::Read) -> std::io::Result<()> {
        let bad = |msg: String| std::io::Error::new(std::io::ErrorKind::InvalidData, msg);
        if read_tag(input)? != "<ScalarFieldView>" {
            return Err(bad("Unknown data.".into()));
        }
        let mut stack: Vec<String> = Vec::new();
        let mut item = "ScalarFieldView".to_owned();
        loop {
            let tag = read_tag(input)?;
            if let Some(close) = tag.strip_prefix("</").and_then(|t| t.strip_suffix('>')) {
                if close != item {
                    return Err(bad(format!(
                        "Unexpected closing tag {close} (expected {item})"
                    )));
                }
                match stack.pop() {
                    Some(parent) if item != "ScalarFieldView" => item = parent,
                    _ => break,
                }
                continue;
            }
            let inner = tag
                .strip_prefix('<')
                .and_then(|t| t.strip_suffix('>'))
                .ok_or_else(|| bad("Unknown data.".into()))?;
            let (name, args) = inner.split_once(' ').unwrap_or((inner, ""));
            stack.push(std::mem::replace(&mut item, name.to_owned()));
            match name {
                "IsoSurfaces" => {
                    let n: usize = args
                        .trim()
                        .strip_prefix("nIso=")
                        .and_then(|n| n.parse().ok())
                        .ok_or_else(|| bad(format!("Failed to parse args \"{args}\".")))?;
                    if n > 0 {
                        self.clear_isosurfaces();
                        for _ in 0..n {
                            let color = read_color(input)?;
                            let level = read_f64(input)? as f32;
                            let mut visible = [0u8; 1];
                            input.read_exact(&mut visible)?;
                            let i = self.add_isosurface(level, color);
                            self.set_isosurface_visible(i, visible[0] != 0);
                        }
                    }
                }
                "Style" => {
                    let background = read_color(input)?;
                    let foreground = read_color(input)?;
                    let highlight = read_color(input)?;
                    self.scene.set_background(background);
                    self.set_foreground_color(foreground);
                    self.set_highlight_color(highlight);
                }
                other => return Err(bad(format!("Unknown entry tag {other}."))),
            }
        }
        Ok(())
    }

    /// Read-only access to the underlying field.
    pub fn field(&self) -> &ScalarField3D {
        self.scene
            .tree()
            .item(self.field_id)
            .expect("the field node lives as long as the view")
    }

    /// Mutable access to the underlying field — configure the cut plane, change
    /// an iso-surface level, etc.
    pub fn field_mut(&mut self) -> &mut ScalarField3D {
        self.scene
            .tree_mut()
            .item_mut(self.field_id)
            .expect("the field node lives as long as the view")
    }

    /// The cut plane, the field's child node (silx `getCutPlanes()[0]`).
    pub fn cut_plane(&self) -> &CutPlane {
        self.scene
            .tree()
            .item(self.cut_plane_id)
            .expect("the cut-plane node lives as long as the view")
    }

    /// Mutable access to the cut plane — position, normal, interpolation…
    /// Operations that read the volume (orientation, colormap) are the
    /// `set_cut_plane_*` methods below.
    pub fn cut_plane_mut(&mut self) -> &mut CutPlane {
        self.scene
            .tree_mut()
            .item_mut(self.cut_plane_id)
            .expect("the cut-plane node lives as long as the view")
    }

    /// Whether the cut plane is drawn (silx `CutPlane.isVisible`; hidden by
    /// default).
    pub fn cut_plane_visible(&self) -> bool {
        self.scene.tree().is_visible(self.cut_plane_id)
    }

    /// Show or hide the cut plane.
    pub fn set_cut_plane_visible(&mut self, visible: bool) {
        self.scene
            .tree_mut()
            .set_visible(self.cut_plane_id, visible);
    }

    /// Run `f` on the cut plane and its field (what a volume-reading
    /// operation needs).
    fn with_cut_plane<R>(&mut self, f: impl FnOnce(&mut CutPlane, &ScalarField3D) -> R) -> R {
        let (plane, field) = self
            .scene
            .tree_mut()
            .child_with_parent_mut::<CutPlane, ScalarField3D>(self.cut_plane_id)
            .expect("the cut plane is a child of the field");
        f(plane, field)
    }

    /// Orient the cut plane along `normal` and centre it (silx
    /// `PlaneOrientationItem`).
    pub fn set_cut_plane_orientation(&mut self, normal: Vec3) {
        self.with_cut_plane(|plane, field| plane.set_orientation(field, normal));
    }

    /// Set a point of the cut plane in the voxel frame (silx
    /// `CutPlane.setPoint`). With `constraint` the point is clipped into the
    /// data bounding box so the plane keeps intersecting the data.
    pub fn set_cut_plane_point(&mut self, point: Vec3, constraint: bool) {
        self.with_cut_plane(|plane, field| {
            plane.set_point(point);
            if constraint {
                plane.keep_in_bbox(field);
            }
        });
    }

    /// Set the cut-plane colormap, resolving autoscale bounds against the data.
    pub fn set_cut_plane_colormap(&mut self, colormap: Colormap) {
        self.with_cut_plane(|plane, field| plane.set_colormap_for(field, colormap));
    }

    /// Fit the cut-plane colormap range to the data, returning `(vmin, vmax)`.
    pub fn autoscale_cut_plane_colormap(&mut self) -> (f64, f64) {
        self.with_cut_plane(|plane, field| plane.autoscale_colormap(field))
    }

    /// Read-only access to the inner scene widget (camera, bounds, background).
    pub fn scene(&self) -> &SceneWidget {
        &self.scene
    }

    /// Mutable access to the inner scene widget — e.g. to apply a viewpoint
    /// preset via [`SceneWidget::camera_mut`] or set the background colour.
    pub fn scene_mut(&mut self) -> &mut SceneWidget {
        &mut self.scene
    }

    /// Set the text labels of the axes (silx `ScalarFieldView.setAxesLabels`,
    /// `ScalarFieldView.py:1307-1319`; `None` leaves an axis unchanged),
    /// forwarded to the inner scene's LabelledAxes chrome.
    pub fn set_axes_labels(
        &mut self,
        xlabel: Option<&str>,
        ylabel: Option<&str>,
        zlabel: Option<&str>,
    ) {
        self.scene.set_axes_labels(xlabel, ylabel, zlabel);
    }

    /// Set the scale of the field — the size of a voxel per axis (silx
    /// `ScalarFieldView.setScale`, `ScalarFieldView.py:1234-1245`: sets the
    /// data group's `_dataScale` transform, then `centerScene()`). A no-op
    /// when unchanged; otherwise the geometry is re-baked and the viewpoint
    /// reset to the new volume box.
    pub fn set_scale(&mut self, render_state: &RenderState, sx: f32, sy: f32, sz: f32) {
        if self.field().transform().scale() == Vec3::new(sx, sy, sz) {
            return;
        }
        self.field_mut().transform_mut().set_scale(sx, sy, sz);
        self.transform_changed(render_state);
    }

    /// The voxel scale set by [`set_scale`](Self::set_scale) (silx `getScale`).
    pub fn scale(&self) -> Vec3 {
        self.field().transform().scale()
    }

    /// Set the translation of the data origin (silx
    /// `ScalarFieldView.setTranslation`, `ScalarFieldView.py:1251-1262`: sets
    /// the data group's `_dataTranslate` transform, then `centerScene()`). A
    /// no-op when unchanged.
    pub fn set_translation(&mut self, render_state: &RenderState, x: f32, y: f32, z: f32) {
        if self.field().transform().translation() == Vec3::new(x, y, z) {
            return;
        }
        self.field_mut().transform_mut().set_translation(x, y, z);
        self.transform_changed(render_state);
    }

    /// The offset set by [`set_translation`](Self::set_translation) (silx
    /// `getTranslation`).
    pub fn translation(&self) -> Vec3 {
        self.field().transform().translation()
    }

    /// Set the scale applied to the whole scene including the axes (silx
    /// `ScalarFieldView.setOuterScale`, `ScalarFieldView.py:1215-1225`),
    /// useful when axis lengths in data space differ a lot. Always followed
    /// by `centerScene`, as in silx.
    pub fn set_outer_scale(&mut self, render_state: &RenderState, sx: f32, sy: f32, sz: f32) {
        self.field_mut().transform_mut().set_outer_scale(sx, sy, sz);
        self.transform_changed(render_state);
    }

    /// The scale set by [`set_outer_scale`](Self::set_outer_scale).
    pub fn outer_scale(&self) -> Vec3 {
        self.field().transform().outer_scale()
    }

    /// Set the 3×3 matrix applied to the data (silx
    /// `ScalarFieldView.setTransformMatrix`, `ScalarFieldView.py:1268-1279`).
    /// A no-op when unchanged.
    pub fn set_transform_matrix(&mut self, render_state: &RenderState, matrix: [[f32; 3]; 3]) {
        if self.transform_matrix() == matrix {
            return;
        }
        self.field_mut().transform_mut().set_matrix(Some(matrix));
        self.transform_changed(render_state);
    }

    /// The matrix set by [`set_transform_matrix`](Self::set_transform_matrix).
    pub fn transform_matrix(&self) -> [[f32; 3]; 3] {
        self.field().transform().matrix()
    }

    /// Shared tail of the transform setters: the scene bounds follow the
    /// transformed volume box with the viewpoint reset (silx `centerScene`),
    /// and the geometry is re-baked through the new transform.
    fn transform_changed(&mut self, render_state: &RenderState) {
        self.scene.tree_mut().sync_children();
        if let Some(bounds) = self.field().bounds() {
            self.scene.set_bounds(render_state, bounds);
        }
    }

    /// The field's iso-surface child nodes, in insertion order (silx
    /// `getIsosurfaces()`).
    fn isosurface_ids(&self) -> Vec<ItemId> {
        let tree = self.scene.tree();
        tree.children(self.field_id)
            .into_iter()
            .filter(|&c| tree.item::<Isosurface>(c).is_some())
            .collect()
    }

    /// Add `iso` as a child of the field and let it read the data (silx
    /// `addIsosurface`). Returns its index among the iso-surfaces.
    fn push_isosurface(&mut self, iso: Isosurface) -> usize {
        let tree = self.scene.tree_mut();
        tree.add(self.field_id, iso)
            .expect("an item accepts item children");
        tree.sync_children();
        self.isosurface_ids().len() - 1
    }

    /// Add a fixed-level iso-surface (silx `addIsosurface`). Returns
    /// the iso-surface index.
    pub fn add_isosurface(&mut self, level: f32, color: Color32) -> usize {
        self.push_isosurface(Isosurface::new(level, color))
    }

    /// Add an auto-level iso-surface (silx `addIsosurface` with a callable).
    /// Returns the iso-surface index.
    pub fn add_auto_isosurface(&mut self, auto: fn(&[f32]) -> f32, color: Color32) -> usize {
        self.push_isosurface(Isosurface::new_auto(auto, color))
    }

    /// The iso-surfaces, in insertion order.
    pub fn isosurfaces(&self) -> Vec<&Isosurface> {
        let tree = self.scene.tree();
        self.isosurface_ids()
            .into_iter()
            .filter_map(|id| tree.item(id))
            .collect()
    }

    /// Make iso-surface `index` follow `auto` and recompute its level from the
    /// data at once (silx `Isosurface.setAutoLevelFunction`). `false` when
    /// `index` is out of range.
    pub fn set_isosurface_auto_level(&mut self, index: usize, auto: fn(&[f32]) -> f32) -> bool {
        let Some(&id) = self.isosurface_ids().get(index) else {
            return false;
        };
        let Some((iso, field)) = self
            .scene
            .tree_mut()
            .child_with_parent_mut::<Isosurface, ScalarField3D>(id)
        else {
            return false;
        };
        iso.set_auto_level(auto);
        iso.resolve(field.data());
        true
    }

    /// Mutable access to one iso-surface (level, colour…).
    pub fn isosurface_mut(&mut self, index: usize) -> Option<&mut Isosurface> {
        let id = *self.isosurface_ids().get(index)?;
        self.scene.tree_mut().item_mut(id)
    }

    /// Whether the iso-surface at `index` is drawn (`false` when out of range).
    pub fn isosurface_visible(&self, index: usize) -> bool {
        self.isosurface_ids()
            .get(index)
            .is_some_and(|&id| self.scene.tree().is_visible(id))
    }

    /// Show or hide the iso-surface at `index`.
    pub fn set_isosurface_visible(&mut self, index: usize, visible: bool) {
        if let Some(&id) = self.isosurface_ids().get(index) {
            self.scene.tree_mut().set_visible(id, visible);
        }
    }

    /// Remove the iso-surface at `index` (silx `removeIsosurface`);
    /// out-of-range is a no-op returning `false`.
    pub fn remove_isosurface(&mut self, index: usize) -> bool {
        match self.isosurface_ids().get(index) {
            Some(&id) => self.scene.tree_mut().remove(id),
            None => false,
        }
    }

    /// Remove all iso-surfaces (silx `clearIsosurfaces`).
    pub fn clear_isosurfaces(&mut self) {
        for id in self.isosurface_ids() {
            self.scene.tree_mut().remove(id);
        }
    }

    /// Pick the field under a click at normalized device coordinates `ndc`
    /// (`x, y ∈ [-1, 1]`), returning the nearest hit's world position and the
    /// field value there, or `None` if the ray misses everything.
    ///
    /// Combines the two pick channels silx's `PositionInfoWidget` reduces to for
    /// a [`ScalarFieldView`]: the iso-surfaces / scatter geometry
    /// ([`SceneWidget::pick`]) and the cut plane
    /// ([`ScalarField3D::pick_cut_plane`]). The nearest by NDC depth wins; the
    /// value is sampled with [`ScalarField3D::value_at`] at the chosen position.
    /// Call after [`show`](ScalarFieldView::show) so the camera aspect is current.
    pub fn pick(&mut self, ndc: (f32, f32)) -> Option<FieldPick> {
        let scene_hit = self.scene.pick(ndc);
        let camera = self.scene.camera();
        let mvp = camera.matrix();

        // Nearest data surface / cut plane, by NDC depth, tracking which item won
        // so the readout can name it (silx PositionInfoWidget Item field). The
        // scene channel holds the iso-surface triangles (`Surface`) and the cut
        // plane's colormapped slice (`VolumeSlice`); everything else that
        // could appear is an iso-surface for a scalar field.
        let mut best: Option<(f32, Vec3, FieldPickItem)> = None;
        if let Some(hit) = scene_hit {
            let item = match hit.kind {
                ScenePickKind::TexturedSurface { .. } | ScenePickKind::VolumeSlice { .. } => {
                    FieldPickItem::CutPlane
                }
                _ => FieldPickItem::Isosurface,
            };
            best = Some((hit.ndc_depth, hit.position, item));
        }
        // The cut plane is also picked against the field directly (its exact
        // slice geometry), competing on depth with the scene channels above.
        if let Some(segment) = picking_segment(camera, ndc)
            && self.cut_plane_visible()
            && let Some(pos) = self.cut_plane().pick(self.field(), segment)
        {
            let depth = mvp.transform_point(pos, true).z;
            if best.is_none_or(|(d, _, _)| depth < d) {
                best = Some((depth, pos, FieldPickItem::CutPlane));
            }
        }

        let (_, position, item) = best?;
        // silx reads the picked data at the rounded index for an iso-surface
        // (`Isosurface._pickFull`) and the floor index for the cut plane
        // (`CutPlane._pickFull`) — never an interpolated sample.
        let value = match item {
            FieldPickItem::Isosurface => self.field().isosurface_value_at(position),
            FieldPickItem::CutPlane => self.field().cut_plane_value_at(position),
        };
        Some(FieldPick {
            position,
            value,
            item,
        })
    }

    /// The readout under `ndc` for the whole scene (silx
    /// `PositionInfoWidget.pick`): the field's iso-surface / cut-plane
    /// [`pick`](Self::pick) competes by depth with every other supported item
    /// kind in the tree (scatters, images, height maps, meshes, …); a later
    /// item wins a depth tie.
    pub fn pick_reading(&mut self, ndc: (f32, f32)) -> Option<PositionReading> {
        let field = self.pick(ndc).map(|p| PositionReading {
            position: p.position,
            item: p.item.label().to_owned(),
            data: p.value.map(f64::from).into_iter().collect(),
            ndc_depth: self
                .scene
                .camera()
                .matrix()
                .transform_point(p.position, true)
                .z,
        });
        let (field_id, cut_id) = (self.field_id, self.cut_plane_id);
        let tree = self.scene.tree();
        let others = self
            .scene
            .pick_reading_where(ndc, &|id| id != cut_id && tree.parent(id) != Some(field_id));
        match (field, others) {
            (Some(f), Some(o)) => Some(if o.ndc_depth <= f.ndc_depth { o } else { f }),
            (f, o) => f.or(o),
        }
    }

    /// Where the cut plane's point goes when a pan-plane drag started at window
    /// pixel `begin` (plane point `begin_point`, pan depth `ndc_z`) reaches
    /// `cur`: the scene-space displacement of the unprojected cursor, moved into
    /// the field's frame, added to `begin_point` and clipped to the volume box
    /// (silx `PlanePan.beginDrag`/`drag`). `None` for a singular camera or
    /// transform.
    pub fn plane_pan_point(
        &self,
        begin_point: Vec3,
        begin: (f32, f32),
        cur: (f32, f32),
        ndc_z: f32,
    ) -> Option<Vec3> {
        let camera = self.scene.camera();
        let size = camera.size();
        let at = |win| {
            let p = unproject_window(camera, win, size, ndc_z)?;
            self.field().scene_to_object(p)
        };
        let moved = begin_point + (at(cur)? - at(begin)?);
        let (lo, hi) = self.field().raw_bounds()?;
        Some(Vec3::new(
            moved.x.clamp(lo.x, hi.x),
            moved.y.clamp(lo.y, hi.y),
            moved.z.clamp(lo.z, hi.z),
        ))
    }

    /// Lay out the view, handle orbit/pan/zoom interaction, and paint. Returns
    /// the egui [`Response`] for the scene rect.
    ///
    /// The "Pan plane" mode follows the cut plane's visibility as silx
    /// `_planeVisibilityChanged`: showing the plane switches to it, hiding the
    /// plane leaves it. A drag in that mode is reported by the scene; call
    /// [`Self::apply_plane_pan`] after this to move the plane.
    pub fn show(&mut self, ui: &mut Ui) -> Response {
        let visible = self.cut_plane_visible();
        self.scene.set_plane_pan_available(visible);
        if visible && !self.plane_was_visible {
            self.set_interactive_mode(SceneInteractiveMode::PanPlane);
        }
        self.plane_was_visible = visible;
        self.update_colors();
        self.scene.show(ui)
    }

    /// Move the cut plane to follow the pan-plane drag the scene reports
    /// (silx `PlanePan`). Returns `true` when the plane moved and the geometry
    /// was re-uploaded.
    pub fn apply_plane_pan(&mut self) -> bool {
        let Some(drag) = self.scene.plane_pan() else {
            self.plane_pan_origin = None;
            return false;
        };
        let origin = *self
            .plane_pan_origin
            .get_or_insert(self.cut_plane().plane().point());
        let Some(point) = self.plane_pan_point(origin, drag.begin, drag.current, drag.ndc_z) else {
            return false;
        };
        if point == self.cut_plane().plane().point() {
            return false;
        }
        self.cut_plane_mut().set_point(point);
        true
    }
}

/// `QDataStream::writeString`: big-endian `u32` length counting the NUL, the
/// bytes, then the NUL.
fn write_tag(out: &mut impl std::io::Write, tag: &str) -> std::io::Result<()> {
    out.write_all(&(tag.len() as u32 + 1).to_be_bytes())?;
    out.write_all(tag.as_bytes())?;
    out.write_all(&[0])
}

fn read_tag(input: &mut impl std::io::Read) -> std::io::Result<String> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > 4096 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bad tag length",
        ));
    }
    let mut bytes = vec![0u8; len];
    input.read_exact(&mut bytes)?;
    bytes.pop(); // the NUL
    String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
}

fn read_f64(input: &mut impl std::io::Read) -> std::io::Result<f64> {
    let mut b = [0u8; 8];
    input.read_exact(&mut b)?;
    Ok(f64::from_be_bytes(b))
}

/// `QColor` in a `QDataStream`: spec byte `1` (Rgb), then alpha, red, green,
/// blue and a pad as big-endian `u16`, each 8-bit channel replicated (`*257`).
fn write_color(out: &mut impl std::io::Write, color: Color32) -> std::io::Result<()> {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    out.write_all(&[1])?;
    for v in [a, r, g, b, 0] {
        out.write_all(&(u16::from(v) * 257).to_be_bytes())?;
    }
    Ok(())
}

fn read_color(input: &mut impl std::io::Read) -> std::io::Result<Color32> {
    let mut spec = [0u8; 1];
    input.read_exact(&mut spec)?;
    if spec[0] != 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "only RGB colours are supported",
        ));
    }
    let mut ch = [0u8; 10];
    input.read_exact(&mut ch)?;
    let c = |i: usize| (u16::from_be_bytes([ch[2 * i], ch[2 * i + 1]]) / 257) as u8;
    Ok(Color32::from_rgba_unmultiplied(c(1), c(2), c(3), c(0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_wgpu::RendererOptions;

    fn view_with_ramp(id: Scene3dId) -> (RenderState, ScalarFieldView) {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            RendererOptions::default(),
        );
        let mut view = ScalarFieldView::new(&rs, id);
        let data: Vec<f32> = (0..5 * 5 * 5).map(|i| i as f32).collect();
        assert!(view.set_data(&rs, &data, 5, 5, 5));
        (rs, view)
    }

    #[test]
    fn outer_scale_scales_the_scene_bounds_and_reframes() {
        let (rs, mut view) = view_with_ramp(80);
        assert_eq!(view.outer_scale(), Vec3::new(1.0, 1.0, 1.0));
        view.set_outer_scale(&rs, 2.0, 1.0, 0.5);
        assert_eq!(view.outer_scale(), Vec3::new(2.0, 1.0, 0.5));
        let (lo, hi) = view.field().bounds().expect("bounds");
        assert_eq!((lo, hi), (Vec3::ZERO, Vec3::new(10.0, 5.0, 2.5)));
    }

    #[test]
    fn transform_matrix_maps_the_data_box_and_is_a_noop_when_unchanged() {
        let (rs, mut view) = view_with_ramp(81);
        // Shear x by z: the box's x extent grows from 5 to 10.
        let m = [[1.0, 0.0, 1.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        view.set_transform_matrix(&rs, m);
        assert_eq!(view.transform_matrix(), m);
        let (lo, hi) = view.field().bounds().expect("bounds");
        assert_eq!((lo, hi), (Vec3::ZERO, Vec3::new(10.0, 5.0, 5.0)));
    }

    #[test]
    fn plane_point_is_clipped_into_the_bounding_box_when_the_data_shrinks() {
        let (rs, mut view) = view_with_ramp(82);
        view.cut_plane_mut().set_point(Vec3::new(4.5, 4.5, 4.5));
        let small = vec![0.0f32; 27];
        assert!(view.set_data(&rs, &small, 3, 3, 3));
        // silx CutPlane._keepPlaneInBBox clips the point to the data bounds.
        assert_eq!(view.cut_plane().plane().point(), Vec3::new(3.0, 3.0, 3.0));
    }

    #[test]
    fn plane_point_is_clipped_into_the_bounding_box_when_the_transform_changes() {
        let (rs, mut view) = view_with_ramp(83);
        view.cut_plane_mut().set_point(Vec3::new(2.5, 2.5, 2.5));
        // Move the point outside the box on purpose, then a transform change
        // must pull it back (silx `_sfViewTransformChanged`).
        view.cut_plane_mut().set_point(Vec3::new(9.0, 2.5, 2.5));
        view.set_scale(&rs, 2.0, 1.0, 1.0);
        assert_eq!(view.cut_plane().plane().point(), Vec3::new(5.0, 2.5, 2.5));
    }

    #[test]
    fn clear_data_empties_the_field_and_the_next_set_data_reframes() {
        let (rs, mut view) = view_with_ramp(84);
        view.clear_data(&rs);
        assert!(view.field().is_empty());
        assert_eq!(view.field().data_range(), None);
        assert_eq!(view.field().bounds(), None);
        assert_eq!(view.scene().center(), Vec3::new(0.5, 0.5, 0.5));
        // `centerScene` runs again on the first data after a clear.
        let data = vec![1.0f32; 4 * 4 * 4];
        assert!(view.set_data(&rs, &data, 4, 4, 4));
        assert_eq!(view.scene().center(), Vec3::new(2.0, 2.0, 2.0));
    }

    #[test]
    fn clear_data_resets_an_auto_level_to_nan_like_silx() {
        let (rs, mut view) = view_with_ramp(86);
        view.add_auto_isosurface(crate::mean_plus_std, Color32::RED);
        assert!(view.isosurfaces()[0].level().is_finite());
        view.clear_data(&rs);
        // silx `Isosurface._update`: auto level and no data -> NaN.
        assert!(view.isosurfaces()[0].level().is_nan());
        // A fixed level is left alone.
        let (rs, mut view) = view_with_ramp(87);
        view.add_isosurface(42.0, Color32::RED);
        view.clear_data(&rs);
        assert_eq!(view.isosurfaces()[0].level(), 42.0);
    }

    #[test]
    fn bounding_box_visibility_hides_the_box_and_the_plane_stroke() {
        let (rs, mut view) = view_with_ramp(85);
        assert!(view.is_bounding_box_visible());
        view.set_bounding_box_visible(&rs, false);
        assert!(!view.is_bounding_box_visible());
        assert!(!view.cut_plane().is_stroke_visible());
        view.set_bounding_box_visible(&rs, true);
        assert!(view.cut_plane().is_stroke_visible());
    }

    #[test]
    fn selected_region_data_range_follows_scale_and_translation_not_outer_scale() {
        let (rs, mut view) = view_with_ramp(86);
        view.set_scale(&rs, 2.0, 1.0, 1.0);
        view.set_translation(&rs, 1.0, 0.0, 0.0);
        view.set_outer_scale(&rs, 3.0, 3.0, 3.0);
        assert!(view.set_selected_region(Some((1, 3)), Some((0, 5)), Some((1, 2))));
        let r = view.selected_region().expect("region");
        assert_eq!(r.array_range, [[1, 3], [0, 5], [1, 2]]);
        assert_eq!(r.data_range, [[3.0, 5.0], [0.0, 5.0], [1.0, 3.0]]);
        assert_eq!(r.scale, Vec3::new(2.0, 1.0, 1.0));
        assert_eq!(r.translation, Vec3::new(1.0, 0.0, 0.0));
    }

    #[test]
    fn cut_plane_image_slices_by_normal_axis_like_silx() {
        let (rs, mut view) = view_with_ramp(87);
        view.set_axes_labels(Some("X"), Some("Y"), Some("Z"));
        view.set_scale(&rs, 2.0, 3.0, 4.0);
        view.set_translation(&rs, 10.0, 20.0, 30.0);
        // data[z][y][x] = z*25 + y*5 + x.
        view.cut_plane_mut().set_normal(Vec3::new(0.0, 0.0, 1.0));
        view.cut_plane_mut().set_point(Vec3::new(2.5, 2.5, 3.5));
        let img = view.cut_plane_image();
        assert!(img.is_valid);
        assert_eq!((img.index, img.shape), (3, (5, 5)));
        assert_eq!(img.data[0], 75.0);
        assert_eq!(img.data[7], 75.0 + 5.0 + 2.0);
        assert_eq!(
            (
                img.x_label.as_str(),
                img.y_label.as_str(),
                img.normal_label.as_str()
            ),
            ("X", "Y", "Z")
        );
        assert_eq!(img.scale, (2.0, 3.0));
        assert_eq!(img.translation, (10.0, 20.0));
        assert_eq!(img.position, 3.0 * 4.0 + 30.0);

        // Normal along y: transposed slice, image axes (z, x) = rows x, cols z.
        view.cut_plane_mut().set_normal(Vec3::new(0.0, 1.0, 0.0));
        view.cut_plane_mut().set_point(Vec3::new(2.5, 1.5, 2.5));
        let img = view.cut_plane_image();
        assert_eq!((img.index, img.shape), (1, (5, 5)));
        // image[row=x][col=z] = z*25 + 1*5 + x
        assert_eq!(img.data[2 * 5 + 3], 3.0 * 25.0 + 5.0 + 2.0);
        assert_eq!(img.x_label, "Z");

        // Plane outside the data, or an oblique normal: invalid.
        view.cut_plane_mut().set_point(Vec3::new(2.5, 9.0, 2.5));
        assert!(!view.cut_plane_image().is_valid);
        view.cut_plane_mut().set_normal(Vec3::new(1.0, 1.0, 0.0));
        assert!(!view.cut_plane_image().is_valid);
    }

    #[test]
    fn config_round_trips_and_uses_the_qdatastream_layout() {
        let (_rs, mut view) = view_with_ramp(88);
        view.add_isosurface(12.5, Color32::from_rgb(1, 2, 3));
        let i = view.add_isosurface(40.0, Color32::from_rgba_unmultiplied(9, 8, 7, 100));
        view.set_isosurface_visible(i, false);
        view.scene_mut()
            .set_background(Color32::from_rgb(10, 20, 30));
        view.set_foreground_color(Color32::from_rgb(40, 50, 60));
        view.set_highlight_color(Color32::from_rgb(70, 80, 90));
        let mut bytes = Vec::new();
        view.save_config(&mut bytes).unwrap();
        // First tag: u32 length 18 (with NUL) + "<ScalarFieldView>" + NUL.
        assert_eq!(&bytes[..4], &18u32.to_be_bytes());
        assert_eq!(&bytes[4..21], b"<ScalarFieldView>");
        assert_eq!(bytes[21], 0);

        let (_rs2, mut other) = view_with_ramp(89);
        other.add_isosurface(1.0, Color32::WHITE);
        other.load_config(&mut bytes.as_slice()).unwrap();
        let isos = other.isosurfaces();
        assert_eq!(isos.len(), 2);
        assert_eq!(
            (isos[0].level(), isos[0].color()),
            (12.5, Color32::from_rgb(1, 2, 3))
        );
        assert_eq!(isos[1].level(), 40.0);
        assert!(!other.isosurface_visible(1));
        assert_eq!(
            isos[1].color(),
            Color32::from_rgba_unmultiplied(9, 8, 7, 100)
        );
        assert_eq!(other.scene().background(), Color32::from_rgb(10, 20, 30));
        assert_eq!(other.foreground, Color32::from_rgb(40, 50, 60));
        assert_eq!(other.highlight, Color32::from_rgb(70, 80, 90));
    }

    #[test]
    fn load_config_rejects_unknown_data_and_unknown_tags() {
        let (_rs, mut view) = view_with_ramp(90);
        let mut bad = Vec::new();
        write_tag(&mut bad, "<Other>").unwrap();
        assert!(view.load_config(&mut bad.as_slice()).is_err());
        let mut unknown = Vec::new();
        write_tag(&mut unknown, "<ScalarFieldView>").unwrap();
        write_tag(&mut unknown, "<Nope>").unwrap();
        assert!(view.load_config(&mut unknown.as_slice()).is_err());
    }
}
