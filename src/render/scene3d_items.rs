//! 3D data items — the `silx.gui.plot3d.items` port.
//!
//! Items hold data plus presentation state (colormap, marker, size) and emit
//! their geometry into a [`Scene3dGeometry`] via [`append_to`](Scatter3D::append_to),
//! the analogue of silx's scene-primitive build. The GPU primitives themselves
//! live in [`crate::render::gpu_scene3d`]; this module is the headless item layer
//! (color mapping + bounds), unit-tested without a GPU.

use std::collections::BTreeSet;

use egui::Color32;

use crate::core::colormap::{Colormap, ColormapName, Normalization};
use crate::core::complex::ComplexMode;
use crate::core::scatter_viz::delaunay;
use crate::core::scene3d::marching_cubes::isosurface as marching_cubes_isosurface;
use crate::core::scene3d::mat4::{Mat4, Vec3, mat4_rotate};
use crate::core::scene3d::plane::{Plane, box_plane_intersect, segment_plane_intersect};
use crate::core::scene3d::transform::Item3DTransform;
use crate::render::gpu_scene3d::{
    ImageInterpolation, PLANE_OUTLINE_WIDTH_PX, PointMarker, Scene3dGeometry, Scene3dImageLayer,
    Scene3dTexturedMesh, flat_normal,
};
use crate::render::scene3d_tree::SceneItem;

/// silx's default plot symbol size in pixels (`_config.DEFAULT_PLOT_SYMBOL_SIZE`).
pub const DEFAULT_SCATTER3D_SIZE: f32 = 6.0;

/// Pick half-extent in pixels of a height-map vertex: silx `_HeightMap._pickFull`
/// adds 1 px to its 0 threshold (`items/image.py:225`).
const HEIGHT_MAP_PICK_PX: f32 = 1.0;

/// Append `build`'s raw geometry through `transform` — the single owner of the
/// bake-time transform application. silx applies the `DataItem3D` transform
/// stack in the scene graph at render time (`items/core.py:288-315`); this
/// port bakes the composed matrix into the channels
/// ([`Scene3dGeometry::apply_transform`]) when the item appends, so rendering
/// and the CPU pick traversal read the same transformed positions by
/// construction. `raw_bounds` are the item's untransformed data bounds,
/// against which bbox-relative rotation centres resolve
/// (`items/core.py:376-405`).
fn append_with_transform(
    transform: &Item3DTransform,
    raw_bounds: Option<(Vec3, Vec3)>,
    geometry: &mut Scene3dGeometry,
    build: impl FnOnce(&mut Scene3dGeometry),
) {
    if transform.is_identity() {
        build(geometry);
    } else {
        let mut local = Scene3dGeometry::new();
        build(&mut local);
        local.apply_transform(&transform.composed_matrix(raw_bounds));
        geometry.extend_from(&local);
    }
}

/// Generate the transform-stack accessors of a 3D item. The stack itself —
/// with the silx public setters `set_scale`/`set_translation`/
/// `set_rotation_center`/`set_rotation`/`set_matrix`
/// (`items/core.py:335-485`) — is [`Item3DTransform`], reached through
/// `transform()`/`transform_mut()` (the names stay on the transform type
/// because some items already use `set_scale` for their 2D pixel scale).
macro_rules! impl_item3d_transform {
    ($ty:ty) => {
        impl $ty {
            /// The item's transform stack (silx `DataItem3D` transforms,
            /// `items/core.py:288-315`).
            pub fn transform(&self) -> &Item3DTransform {
                &self.transform
            }

            /// Mutable access to the transform stack — e.g.
            /// `item.transform_mut().set_scale(2.0, 2.0, 1.0)` (silx
            /// `setScale`, `items/core.py:335-345`). Applied on the next
            /// `append_to`; [`Self::bounds`] reflects it immediately.
            pub fn transform_mut(&mut self) -> &mut Item3DTransform {
                &mut self.transform
            }
        }
    };
}

/// A 3D scatter plot: per-point `(x, y, z)` positions coloured by a per-point
/// `value` through a [`Colormap`], drawn as [`PointMarker`] sprites of one size.
///
/// Port of silx `plot3d.items.Scatter3D` (`DataItem3D` + `ColormapMixIn` +
/// `SymbolMixIn`). silx colours points on the GPU from a colormap texture; here
/// the mapping is done on the CPU via [`Colormap::color_at`] when building the
/// geometry — simpler, and points are few relative to image rasters.
#[derive(Clone, Debug)]
pub struct Scatter3D {
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
    values: Vec<f64>,
    colormap: Colormap,
    marker: PointMarker,
    size: f32,
    sizes: Option<Vec<f32>>,
    size_scale: f32,
    transform: Item3DTransform,
}

impl Default for Scatter3D {
    fn default() -> Self {
        Self::new()
    }
}

impl Scatter3D {
    /// Point x coordinates (silx `Scatter3D.getXData`).
    pub fn x_data(&self) -> &[f32] {
        &self.x
    }

    /// Point y coordinates (silx `getYData`).
    pub fn y_data(&self) -> &[f32] {
        &self.y
    }

    /// Point z coordinates (silx `getZData`).
    pub fn z_data(&self) -> &[f32] {
        &self.z
    }

    /// Point values (silx `getValueData`).
    pub fn value_data(&self) -> &[f64] {
        &self.values
    }

    /// The marker shape (silx `getSymbol`).
    pub fn marker(&self) -> PointMarker {
        self.marker
    }

    /// The single marker size in pixels (silx `getSymbolSize`).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// An empty scatter with silx defaults: the gray colormap over `[0, 1]`,
    /// circle markers at [`DEFAULT_SCATTER3D_SIZE`].
    pub fn new() -> Self {
        Self {
            x: Vec::new(),
            y: Vec::new(),
            z: Vec::new(),
            values: Vec::new(),
            colormap: Colormap::autoscale(ColormapName::Gray),
            marker: PointMarker::Circle,
            size: DEFAULT_SCATTER3D_SIZE,
            sizes: None,
            size_scale: 1.0,
            transform: Item3DTransform::default(),
        }
    }

    /// Replace the point data (silx `Scatter3D.setData`). `y`, `z` and `values`
    /// are either `x`'s length or a single value broadcast to every point
    /// (`x` takes no single value); on a length mismatch the data is left
    /// unchanged and `false` is returned.
    pub fn set_data(&mut self, x: &[f32], y: &[f32], z: &[f32], values: &[f64]) -> bool {
        let n = x.len();
        let fits = |len: usize| len == n || len == 1;
        if !(fits(y.len()) && fits(z.len()) && fits(values.len())) {
            return false;
        }
        fn spread<T: Copy>(v: &[T], n: usize) -> Vec<T> {
            if v.len() == n {
                v.to_vec()
            } else {
                vec![v[0]; n]
            }
        }
        self.x = x.to_vec();
        self.y = spread(y, n);
        self.z = spread(z, n);
        self.values = spread(values, n);
        self.resolve_colormap();
        true
    }

    /// Builder form of [`set_data`](Self::set_data); a length mismatch leaves the
    /// data empty.
    pub fn with_data(mut self, x: &[f32], y: &[f32], z: &[f32], values: &[f64]) -> Self {
        self.set_data(x, y, z, values);
        self
    }

    /// Set the colormap (silx `ColormapMixIn.setColormap`). An autoscale
    /// colormap immediately resolves its range to the current data.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.resolve_colormap();
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.set_colormap(colormap);
        self
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap (e.g. to set the value range directly).
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Refresh the autoscale bounds of the colormap from the current values —
    /// silx `_syncSceneColormap` pushing `getColormapRange(data)` on every data
    /// or colormap change. A no-op for a fully pinned colormap.
    fn resolve_colormap(&mut self) {
        self.colormap = self.colormap.resolve(&self.values);
    }

    /// Fit the colormap's value range to the current data with `mode` (silx's
    /// colormap autoscale over the value array), returning the new `(vmin, vmax)`.
    /// With no data the range falls back to the autoscale default, matching
    /// [`AutoscaleMode::range`].
    pub fn autoscale_colormap(&mut self) -> (f64, f64) {
        let (vmin, vmax) = self.colormap.autoscale_range(&self.values);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// Set the marker shape (silx `SymbolMixIn.setSymbol`).
    pub fn set_marker(&mut self, marker: PointMarker) {
        self.marker = marker;
    }

    /// Builder form of [`set_marker`](Self::set_marker).
    pub fn with_marker(mut self, marker: PointMarker) -> Self {
        self.marker = marker;
        self
    }

    /// Set the marker size in pixels (silx `SymbolMixIn.setSymbolSize`), clamped
    /// to be non-negative.
    pub fn set_size(&mut self, size: f32) {
        self.size = size.max(0.0);
        self.sizes = None;
    }

    /// Give every point its own marker size in pixels (silx `setSymbolSize`
    /// with an array); a later [`set_size`](Self::set_size) goes back to one
    /// size. Points past the end of `sizes` take the single size.
    pub fn set_sizes(&mut self, sizes: &[f32]) {
        self.sizes = Some(sizes.iter().map(|s| s.max(0.0)).collect());
    }

    /// The per-point sizes, if set (silx `getSymbolSize` on an array).
    pub fn sizes(&self) -> Option<&[f32]> {
        self.sizes.as_deref()
    }

    /// Multiplier applied to every drawn marker size (silx
    /// `SymbolMixIn.setSymbolSizeScaleFactor`), default 1.
    pub fn set_size_scale_factor(&mut self, factor: f32) {
        self.size_scale = factor;
    }

    /// The marker size scale factor.
    pub fn size_scale_factor(&self) -> f32 {
        self.size_scale
    }

    /// Marker and drawn size of point `i`: silx `_getSceneSymbol` size times
    /// the scale factor.
    fn symbol_at(&self, i: usize) -> (PointMarker, f32) {
        let size = self
            .sizes
            .as_ref()
            .and_then(|s| s.get(i))
            .copied()
            .unwrap_or(self.size);
        let (marker, size) = self.marker.scene_symbol(size);
        (marker, size * self.size_scale)
    }

    /// Builder form of [`set_size`](Self::set_size).
    pub fn with_size(mut self, size: f32) -> Self {
        self.set_size(size);
        self
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.x.len()
    }

    /// True when there are no points.
    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    /// Raw (untransformed) data bounds over the points.
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        if self.is_empty() {
            return None;
        }
        let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for i in 0..self.len() {
            let (px, py, pz) = (self.x[i], self.y[i], self.z[i]);
            min.x = min.x.min(px);
            min.y = min.y.min(py);
            min.z = min.z.min(pz);
            max.x = max.x.max(px);
            max.y = max.y.max(py);
            max.z = max.z.max(pz);
        }
        Some((min, max))
    }

    /// Axis-aligned scene bounds `(min, max)` over the points, through the
    /// item's transform (silx `DataItem3D` bounds, `transformed=True`), or
    /// `None` when empty. Useful to frame a
    /// [`crate::widget::scene_widget::SceneWidget`].
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this scatter's points (coloured through the colormap) to
    /// `geometry`, ready to upload via [`crate::render::gpu_scene3d::set_scene3d`].
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        append_with_transform(&self.transform, self.raw_bounds(), geometry, |g| {
            for i in 0..self.len() {
                let [r, gr, b, a] = self.colormap.color_at(self.values[i]);
                let (marker, size) = self.symbol_at(i);
                g.add_point(
                    [self.x[i], self.y[i], self.z[i]],
                    Color32::from_rgba_unmultiplied(r, gr, b, a),
                    size,
                    marker,
                );
            }
        });
    }
}

impl_item3d_transform!(Scatter3D);

/// silx default line width for a [`Scatter2D`] in LINES mode
/// (`Scatter2D.__init__`: `self._lineWidth = 1.0`).
pub const DEFAULT_SCATTER2D_LINE_WIDTH: f32 = 1.0;

/// How a [`Scatter2D`]'s `(x, y, value)` data is drawn (silx
/// `ScatterVisualizationMixIn.Visualization`, restricted to the three modes
/// `Scatter2D` supports).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Scatter2DVisualization {
    /// A marker sprite at each point, coloured by its value (silx `POINTS` —
    /// uses `symbol` + `symbolSize`).
    #[default]
    Points,
    /// The edges of the points' Delaunay triangulation, coloured by value (silx
    /// `LINES` — uses `lineWidth`).
    Lines,
    /// The filled Delaunay triangles, coloured by value (silx `SOLID`).
    Solid,
}

/// A 2D scatter `(x, y, value)` placed in the 3D scene: the points lie on the
/// `z = 0` plane, or are lifted to `z = value` in height-map mode. The value
/// drives a [`Colormap`], and the data is drawn as markers, triangulation edges,
/// or filled triangles per its [`Scatter2DVisualization`].
///
/// Port of silx `plot3d.items.Scatter2D` (`DataItem3D` + `ColormapMixIn` +
/// `SymbolMixIn` + `ScatterVisualizationMixIn`). The LINES/SOLID modes triangulate
/// `(x, y)` with [`delaunay`] (silx's matplotlib `Triangulation`); as for
/// [`Scatter3D`] the value→colour mapping is done on the CPU via
/// [`Colormap::color_at`] rather than silx's GPU colormap texture. SOLID uses one
/// flat face normal per triangle (silx's per-triangle normals in height-map mode;
/// the `(0, 0, 1)` plane normal when flat).
#[derive(Clone, Debug)]
pub struct Scatter2D {
    x: Vec<f64>,
    y: Vec<f64>,
    values: Vec<f64>,
    colormap: Colormap,
    marker: PointMarker,
    size: f32,
    sizes: Option<Vec<f32>>,
    size_scale: f32,
    line_width: f32,
    height_map: bool,
    visualization: Scatter2DVisualization,
    transform: Item3DTransform,
}

impl Default for Scatter2D {
    fn default() -> Self {
        Self::new()
    }
}

impl Scatter2D {
    /// Point x coordinates (silx `Scatter2D.getXData`).
    pub fn x_data(&self) -> &[f64] {
        &self.x
    }

    /// Point y coordinates (silx `getYData`).
    pub fn y_data(&self) -> &[f64] {
        &self.y
    }

    /// Point values (silx `getValueData`).
    pub fn value_data(&self) -> &[f64] {
        &self.values
    }

    /// The marker shape (silx `getSymbol`).
    pub fn marker(&self) -> PointMarker {
        self.marker
    }

    /// The single marker size in pixels (silx `getSymbolSize`).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// An empty scatter with silx defaults: the gray colormap over `[0, 1]`,
    /// circle markers at [`DEFAULT_SCATTER3D_SIZE`], POINTS visualization, flat
    /// (not height-map).
    pub fn new() -> Self {
        Self {
            x: Vec::new(),
            y: Vec::new(),
            values: Vec::new(),
            colormap: Colormap::autoscale(ColormapName::Gray),
            marker: PointMarker::Circle,
            size: DEFAULT_SCATTER3D_SIZE,
            sizes: None,
            size_scale: 1.0,
            line_width: DEFAULT_SCATTER2D_LINE_WIDTH,
            height_map: false,
            visualization: Scatter2DVisualization::Points,
            transform: Item3DTransform::default(),
        }
    }

    /// Replace the point data (silx `Scatter2D.setData`). `x` and `y` must be
    /// the same length and `values` either that length or a single scalar,
    /// which is broadcast to every point; on a length mismatch the data is
    /// left unchanged and `false` is returned (silx asserts equal lengths).
    pub fn set_data(&mut self, x: &[f64], y: &[f64], values: &[f64]) -> bool {
        let n = x.len();
        if y.len() != n || (values.len() != n && values.len() != 1) {
            return false;
        }
        self.x = x.to_vec();
        self.y = y.to_vec();
        self.values = if values.len() == n {
            values.to_vec()
        } else {
            vec![values[0]; n]
        };
        self.resolve_colormap();
        true
    }

    /// Builder form of [`set_data`](Self::set_data); a length mismatch leaves the
    /// data empty.
    pub fn with_data(mut self, x: &[f64], y: &[f64], values: &[f64]) -> Self {
        self.set_data(x, y, values);
        self
    }

    /// Set the colormap (silx `ColormapMixIn.setColormap`). An autoscale
    /// colormap immediately resolves its range to the current data.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.resolve_colormap();
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.set_colormap(colormap);
        self
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap (e.g. to set the value range directly).
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Refresh the colormap's autoscale bounds from the current values (silx
    /// `_syncSceneColormap`); a no-op for a pinned colormap.
    fn resolve_colormap(&mut self) {
        self.colormap = self.colormap.resolve(&self.values);
    }

    /// Fit the colormap's value range to the current data with `mode`, returning
    /// the new `(vmin, vmax)` (as [`Scatter3D::autoscale_colormap`]).
    pub fn autoscale_colormap(&mut self) -> (f64, f64) {
        let (vmin, vmax) = self.colormap.autoscale_range(&self.values);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// Set the visualization mode (silx `ScatterVisualizationMixIn.setVisualization`).
    pub fn set_visualization(&mut self, visualization: Scatter2DVisualization) {
        self.visualization = visualization;
    }

    /// Builder form of [`set_visualization`](Self::set_visualization).
    pub fn with_visualization(mut self, visualization: Scatter2DVisualization) -> Self {
        self.visualization = visualization;
        self
    }

    /// The current visualization mode.
    pub fn visualization(&self) -> Scatter2DVisualization {
        self.visualization
    }

    /// Display the value as the `z` coordinate (silx `Scatter2D.setHeightMap`);
    /// when `false` the points lie on the `z = 0` plane.
    pub fn set_height_map(&mut self, height_map: bool) {
        self.height_map = height_map;
    }

    /// Builder form of [`set_height_map`](Self::set_height_map).
    pub fn with_height_map(mut self, height_map: bool) -> Self {
        self.height_map = height_map;
        self
    }

    /// Whether the value is displayed as a height map (silx `isHeightMap`).
    pub fn is_height_map(&self) -> bool {
        self.height_map
    }

    /// Set the marker shape used in POINTS mode (silx `SymbolMixIn.setSymbol`).
    pub fn set_marker(&mut self, marker: PointMarker) {
        self.marker = marker;
    }

    /// Builder form of [`set_marker`](Self::set_marker).
    pub fn with_marker(mut self, marker: PointMarker) -> Self {
        self.marker = marker;
        self
    }

    /// Set the marker size in pixels used in POINTS mode
    /// (silx `SymbolMixIn.setSymbolSize`), clamped to be non-negative.
    pub fn set_size(&mut self, size: f32) {
        self.size = size.max(0.0);
        self.sizes = None;
    }

    /// Give every point its own marker size in pixels (silx `setSymbolSize`
    /// with an array); a later [`set_size`](Self::set_size) goes back to one
    /// size. Points past the end of `sizes` take the single size.
    pub fn set_sizes(&mut self, sizes: &[f32]) {
        self.sizes = Some(sizes.iter().map(|s| s.max(0.0)).collect());
    }

    /// The per-point sizes, if set (silx `getSymbolSize` on an array).
    pub fn sizes(&self) -> Option<&[f32]> {
        self.sizes.as_deref()
    }

    /// Multiplier applied to every drawn marker size (silx
    /// `SymbolMixIn.setSymbolSizeScaleFactor`), default 1.
    pub fn set_size_scale_factor(&mut self, factor: f32) {
        self.size_scale = factor;
    }

    /// The marker size scale factor.
    pub fn size_scale_factor(&self) -> f32 {
        self.size_scale
    }

    /// Marker and drawn size of point `i`: silx `_getSceneSymbol` size times
    /// the scale factor.
    fn symbol_at(&self, i: usize) -> (PointMarker, f32) {
        let size = self
            .sizes
            .as_ref()
            .and_then(|s| s.get(i))
            .copied()
            .unwrap_or(self.size);
        let (marker, size) = self.marker.scene_symbol(size);
        (marker, size * self.size_scale)
    }

    /// Builder form of [`set_size`](Self::set_size).
    pub fn with_size(mut self, size: f32) -> Self {
        self.set_size(size);
        self
    }

    /// Set the line width in pixels used in LINES mode (silx
    /// `Scatter2D.setLineWidth`). silx asserts `width >= 1`: a smaller or NaN
    /// width is rejected and the previous one stays.
    pub fn set_line_width(&mut self, width: f32) {
        if width >= 1.0 {
            self.line_width = width;
        }
    }

    /// Builder form of [`set_line_width`](Self::set_line_width).
    pub fn with_line_width(mut self, width: f32) -> Self {
        self.set_line_width(width);
        self
    }

    /// The line width used in LINES mode.
    pub fn line_width(&self) -> f32 {
        self.line_width
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.x.len()
    }

    /// True when there are no points.
    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    /// The `z` coordinate of point `i`: its value in height-map mode, else the
    /// `z = 0` plane (silx `_updateScene`: `z = value if heightMap else 0.0`).
    fn z(&self, i: usize) -> f32 {
        if self.height_map {
            self.values[i] as f32
        } else {
            0.0
        }
    }

    /// World position of point `i`.
    fn position(&self, i: usize) -> [f32; 3] {
        [self.x[i] as f32, self.y[i] as f32, self.z(i)]
    }

    /// Linear-premultiplied RGBA of point `i` through the colormap.
    fn color_rgba(&self, i: usize) -> [f32; 4] {
        let [r, g, b, a] = self.colormap.color_at(self.values[i]);
        egui::Rgba::from(Color32::from_rgba_unmultiplied(r, g, b, a)).to_array()
    }

    /// Raw (untransformed) data bounds over the points.
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        if self.is_empty() {
            return None;
        }
        let positions: Vec<[f32; 3]> = (0..self.len()).map(|i| self.position(i)).collect();
        positions_bounds(&positions)
    }

    /// Axis-aligned scene bounds `(min, max)` over the points, through the
    /// item's transform (silx `DataItem3D` bounds, `transformed=True`), or
    /// `None` when empty. In flat mode raw `z` collapses to `[0, 0]`; in
    /// height-map mode it spans the value range.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this scatter's geometry to `geometry` per its visualization mode,
    /// ready to upload via [`crate::render::gpu_scene3d::set_scene3d`]. LINES and
    /// SOLID triangulate `(x, y)`; a degenerate input (fewer than 3 points or all
    /// collinear) yields an empty triangulation and so draws nothing, matching
    /// silx skipping the renderer when the Delaunay tesselation fails.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.is_empty() {
            return;
        }
        append_with_transform(&self.transform, self.raw_bounds(), geometry, |g| {
            self.append_raw(g)
        });
    }

    /// Build the raw (untransformed) geometry — see [`Self::append_to`].
    fn append_raw(&self, geometry: &mut Scene3dGeometry) {
        match self.visualization {
            Scatter2DVisualization::Points => {
                for i in 0..self.len() {
                    let [r, g, b, a] = self.colormap.color_at(self.values[i]);
                    let (marker, size) = self.symbol_at(i);
                    geometry.add_point_2d(
                        self.position(i),
                        Color32::from_rgba_unmultiplied(r, g, b, a),
                        size,
                        marker,
                    );
                }
            }
            Scatter2DVisualization::Lines => {
                let tri = delaunay(&self.x, &self.y);
                // Unique undirected edges of the triangulation (silx
                // `triangleToLineIndices(unicity=True)`), sorted for determinism.
                let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
                for &[i0, i1, i2] in &tri.triangles {
                    for (a, b) in [(i0, i1), (i1, i2), (i2, i0)] {
                        edges.insert((a.min(b), a.max(b)));
                    }
                }
                for (a, b) in edges {
                    geometry.add_wide_line_gradient(
                        self.position(a),
                        self.position(b),
                        self.color_rgba(a),
                        self.color_rgba(b),
                        self.line_width,
                    );
                }
                // silx picks LINES mode at the data points (5 px square), not
                // along the segments (items/scatter.py:509-511 → _pickPoints
                // threshold=5.0); anchor every data point for the pick path.
                for i in 0..self.len() {
                    geometry.add_line_pick_anchor(self.position(i));
                }
            }
            Scatter2DVisualization::Solid => {
                let tri = delaunay(&self.x, &self.y);
                for &[i0, i1, i2] in &tri.triangles {
                    let p = [self.position(i0), self.position(i1), self.position(i2)];
                    let rgba = [
                        self.color_rgba(i0),
                        self.color_rgba(i1),
                        self.color_rgba(i2),
                    ];
                    let normal = flat_normal(p[0], p[1], p[2]);
                    geometry.add_mesh_triangle_rgba_indexed(p, rgba, [normal; 3], [i0, i1, i2]);
                }
            }
        }
    }
}

impl_item3d_transform!(Scatter2D);

/// How a mesh's flat vertex stream is grouped into triangles (silx
/// `Mesh.setData` `mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MeshDrawMode {
    /// Independent triangles: vertices `(0,1,2), (3,4,5), …`.
    #[default]
    Triangles,
    /// Triangle strip: vertices `(0,1,2), (1,2,3), (2,3,4), …`.
    TriangleStrip,
    /// Triangle fan: vertices `(0,1,2), (0,2,3), (0,3,4), …`.
    Fan,
}

/// Mesh vertex colouring (silx accepts a single colour or one colour per vertex).
#[derive(Clone, Debug)]
pub enum MeshColor {
    /// One colour shared by every vertex.
    Uniform(Color32),
    /// One colour per vertex (must match the vertex count).
    PerVertex(Vec<Color32>),
}

/// Expand a draw mode into triangles of *vertex indices*. When `indices` is given
/// the vertex stream is `indices` (unindexed); otherwise it is `0..n_vertices` in
/// order. Mirrors silx `utils.unindexArrays` + the per-mode reshape/expand in
/// `_MeshBase._pickFull` (triangle `i` uses stream `i, i+1, i+2` for strips; the
/// shared apex `0` plus `i, i+1` for fans). The single owner of mesh topology so
/// [`Mesh3D`] and [`ColormapMesh3D`] expand identically.
fn expand_triangles(
    mode: MeshDrawMode,
    n_vertices: usize,
    indices: Option<&[u32]>,
) -> Vec<[usize; 3]> {
    let stream: Vec<usize> = match indices {
        Some(idx) => idx.iter().map(|&i| i as usize).collect(),
        None => (0..n_vertices).collect(),
    };
    let n = stream.len();
    let mut tris = Vec::new();
    match mode {
        MeshDrawMode::Triangles => {
            for c in stream.as_chunks::<3>().0 {
                tris.push([c[0], c[1], c[2]]);
            }
        }
        MeshDrawMode::TriangleStrip => {
            for i in 0..n.saturating_sub(2) {
                tris.push([stream[i], stream[i + 1], stream[i + 2]]);
            }
        }
        MeshDrawMode::Fan => {
            for i in 1..n.saturating_sub(1) {
                tris.push([stream[0], stream[i], stream[i + 1]]);
            }
        }
    }
    tris
}

/// Common length/range validation for mesh `setData`: per-vertex `normals` (if
/// any) must match the vertex count, every `index` (if any) must be in range,
/// and the vertex count must suit the draw `mode`.
fn mesh_attrs_valid(
    n: usize,
    normals: Option<&[[f32; 3]]>,
    indices: Option<&[u32]>,
    mode: MeshDrawMode,
) -> bool {
    // silx `Geometry.__init__`: a non-empty vertex stream (the indices when
    // given) needs at least 3 vertices, a multiple of 3 for `triangles`.
    let stream = indices.map_or(n, <[u32]>::len);
    if stream != 0 && (stream < 3 || (mode == MeshDrawMode::Triangles && !stream.is_multiple_of(3)))
    {
        return false;
    }
    if let Some(ns) = normals
        && ns.len() != n
    {
        return false;
    }
    if let Some(idx) = indices
        && idx.iter().any(|&i| i as usize >= n)
    {
        return false;
    }
    true
}

/// Axis-aligned bounds `(min, max)` over a `(N, 3)` position array, or `None`
/// when empty (silx `DataItem3D.getBounds`).
fn positions_bounds(positions: &[[f32; 3]]) -> Option<(Vec3, Vec3)> {
    if positions.is_empty() {
        return None;
    }
    let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &[px, py, pz] in positions {
        min.x = min.x.min(px);
        min.y = min.y.min(py);
        min.z = min.z.min(pz);
        max.x = max.x.max(px);
        max.y = max.y.max(py);
        max.z = max.z.max(pz);
    }
    Some((min, max))
}

/// A triangle mesh with solid (per-vertex or uniform) vertex colours.
///
/// Port of silx `plot3d.items.Mesh` (a `DataItem3D` wrapping a
/// `scene.primitives.Mesh3D`). Vertices carry positions, colours and optional
/// normals; when no normals are supplied the geometric flat face normal is used
/// per triangle (via `flat_normal`), so the headlight still shades the surface.
/// Strips and fans are expanded to a triangle list on the CPU since the GPU path
/// is `TriangleList` only.
#[derive(Clone, Debug)]
pub struct Mesh3D {
    positions: Vec<[f32; 3]>,
    colors: MeshColor,
    normals: Option<Vec<[f32; 3]>>,
    mode: MeshDrawMode,
    indices: Option<Vec<u32>>,
    transform: Item3DTransform,
}

impl Default for Mesh3D {
    fn default() -> Self {
        Self::new()
    }
}

impl Mesh3D {
    /// Vertex positions (silx `Mesh.getPositionData`).
    pub fn position_data(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Vertex colours (silx `getColorData`).
    pub fn color_data(&self) -> &MeshColor {
        &self.colors
    }

    /// Vertex normals, if any (silx `getNormalData`).
    pub fn normal_data(&self) -> Option<&[[f32; 3]]> {
        self.normals.as_deref()
    }

    /// Vertex indices, if any (silx `getIndices`).
    pub fn indices(&self) -> Option<&[u32]> {
        self.indices.as_deref()
    }

    /// An empty mesh (white, `Triangles` mode).
    pub fn new() -> Self {
        Self {
            positions: Vec::new(),
            colors: MeshColor::Uniform(Color32::WHITE),
            normals: None,
            mode: MeshDrawMode::Triangles,
            indices: None,
            transform: Item3DTransform::default(),
        }
    }

    /// Set the mesh geometry (silx `Mesh.setData`). Returns `false` (leaving the
    /// mesh unchanged) when the attributes are inconsistent: per-vertex colours or
    /// normals not matching the vertex count, or an out-of-range index. An empty
    /// `positions` clears the mesh and returns `true` (silx treats it as no mesh).
    pub fn set_data(
        &mut self,
        positions: &[[f32; 3]],
        colors: MeshColor,
        normals: Option<&[[f32; 3]]>,
        mode: MeshDrawMode,
        indices: Option<&[u32]>,
    ) -> bool {
        let n = positions.len();
        if let MeshColor::PerVertex(cs) = &colors
            && cs.len() != n
        {
            return false;
        }
        if !mesh_attrs_valid(n, normals, indices, mode) {
            return false;
        }
        self.positions = positions.to_vec();
        self.colors = colors;
        self.normals = normals.map(<[[f32; 3]]>::to_vec);
        self.mode = mode;
        self.indices = indices.map(<[u32]>::to_vec);
        true
    }

    /// Builder form of [`set_data`](Self::set_data); inconsistent attributes leave
    /// the mesh empty.
    pub fn with_data(
        mut self,
        positions: &[[f32; 3]],
        colors: MeshColor,
        normals: Option<&[[f32; 3]]>,
        mode: MeshDrawMode,
        indices: Option<&[u32]>,
    ) -> Self {
        self.set_data(positions, colors, normals, mode, indices);
        self
    }

    /// The drawing mode.
    pub fn mode(&self) -> MeshDrawMode {
        self.mode
    }

    /// Number of vertices.
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    /// True when there are no vertices.
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Axis-aligned scene bounds `(min, max)` through the item's transform
    /// (silx `DataItem3D` bounds, `transformed=True`), or `None` when empty.
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        positions_bounds(&self.positions)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this mesh's triangles to `geometry` for upload via
    /// [`crate::render::gpu_scene3d::set_scene3d`].
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        append_with_transform(
            &self.transform,
            positions_bounds(&self.positions),
            geometry,
            |g| {
                for [i0, i1, i2] in
                    expand_triangles(self.mode, self.positions.len(), self.indices.as_deref())
                {
                    let p = [self.positions[i0], self.positions[i1], self.positions[i2]];
                    let normals = match &self.normals {
                        Some(ns) => [ns[i0], ns[i1], ns[i2]],
                        None => [flat_normal(p[0], p[1], p[2]); 3],
                    };
                    let rgba = match &self.colors {
                        MeshColor::Uniform(c) => [egui::Rgba::from(*c).to_array(); 3],
                        MeshColor::PerVertex(cs) => [
                            egui::Rgba::from(cs[i0]).to_array(),
                            egui::Rgba::from(cs[i1]).to_array(),
                            egui::Rgba::from(cs[i2]).to_array(),
                        ],
                    };
                    g.add_mesh_triangle_rgba_indexed(p, rgba, normals, [i0, i1, i2]);
                }
            },
        );
    }

    /// Position of vertex `index` (silx `Mesh.getPositionData`, the data of a
    /// pick).
    pub fn position_at(&self, index: usize) -> Option<[f32; 3]> {
        self.positions.get(index).copied()
    }
}

impl_item3d_transform!(Mesh3D);

/// A triangle mesh whose vertex colours come from a per-vertex scalar `value`
/// mapped through a [`Colormap`].
///
/// Port of silx `plot3d.items.ColormapMesh` (`_MeshBase` + `ColormapMixIn`,
/// wrapping a `scene.primitives.ColormapMesh3D`). silx maps values to colours on
/// the GPU from a colormap texture; here the mapping is done on the CPU via
/// [`Colormap::color_at`] when building the geometry (as for [`Scatter3D`]).
#[derive(Clone, Debug)]
pub struct ColormapMesh3D {
    positions: Vec<[f32; 3]>,
    values: Vec<f64>,
    normals: Option<Vec<[f32; 3]>>,
    mode: MeshDrawMode,
    indices: Option<Vec<u32>>,
    colormap: Colormap,
    transform: Item3DTransform,
}

impl Default for ColormapMesh3D {
    fn default() -> Self {
        Self::new()
    }
}

impl ColormapMesh3D {
    /// Vertex positions (silx `ColormapMesh.getPositionData`).
    pub fn position_data(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Vertex values (silx `getValueData`).
    pub fn value_data(&self) -> &[f64] {
        &self.values
    }

    /// Vertex normals, if any (silx `getNormalData`).
    pub fn normal_data(&self) -> Option<&[[f32; 3]]> {
        self.normals.as_deref()
    }

    /// Vertex indices, if any (silx `getIndices`).
    pub fn indices(&self) -> Option<&[u32]> {
        self.indices.as_deref()
    }

    /// An empty colormap mesh with silx defaults: the gray colormap over
    /// `[0, 1]`, `Triangles` mode.
    pub fn new() -> Self {
        Self {
            positions: Vec::new(),
            values: Vec::new(),
            normals: None,
            mode: MeshDrawMode::Triangles,
            indices: None,
            colormap: Colormap::autoscale(ColormapName::Gray),
            transform: Item3DTransform::default(),
        }
    }

    /// Set the mesh geometry (silx `ColormapMesh.setData`). Returns `false`
    /// (leaving the mesh unchanged) when `values`, per-vertex `normals`, or
    /// `indices` are inconsistent with the vertex count. An empty `positions`
    /// clears the mesh and returns `true`.
    pub fn set_data(
        &mut self,
        positions: &[[f32; 3]],
        values: &[f64],
        normals: Option<&[[f32; 3]]>,
        mode: MeshDrawMode,
        indices: Option<&[u32]>,
    ) -> bool {
        let n = positions.len();
        if values.len() != n {
            return false;
        }
        if !mesh_attrs_valid(n, normals, indices, mode) {
            return false;
        }
        self.positions = positions.to_vec();
        self.values = values.to_vec();
        self.normals = normals.map(<[[f32; 3]]>::to_vec);
        self.mode = mode;
        self.indices = indices.map(<[u32]>::to_vec);
        self.resolve_colormap();
        true
    }

    /// Builder form of [`set_data`](Self::set_data); inconsistent attributes leave
    /// the mesh empty.
    pub fn with_data(
        mut self,
        positions: &[[f32; 3]],
        values: &[f64],
        normals: Option<&[[f32; 3]]>,
        mode: MeshDrawMode,
        indices: Option<&[u32]>,
    ) -> Self {
        self.set_data(positions, values, normals, mode, indices);
        self
    }

    /// Set the colormap (silx `ColormapMixIn.setColormap`). An autoscale
    /// colormap immediately resolves its range to the current data.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.resolve_colormap();
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.set_colormap(colormap);
        self
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Refresh the colormap's autoscale bounds from the current values (silx
    /// `_syncSceneColormap`); a no-op for a pinned colormap.
    fn resolve_colormap(&mut self) {
        self.colormap = self.colormap.resolve(&self.values);
    }

    /// Fit the colormap's value range to the current data with `mode`, returning
    /// the new `(vmin, vmax)` (as [`Scatter3D::autoscale_colormap`]).
    pub fn autoscale_colormap(&mut self) -> (f64, f64) {
        let (vmin, vmax) = self.colormap.autoscale_range(&self.values);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// The drawing mode.
    pub fn mode(&self) -> MeshDrawMode {
        self.mode
    }

    /// Number of vertices.
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    /// True when there are no vertices.
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Axis-aligned scene bounds `(min, max)` through the item's transform
    /// (silx `DataItem3D` bounds, `transformed=True`), or `None` when empty.
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        positions_bounds(&self.positions)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this mesh's triangles (coloured through the colormap) to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        append_with_transform(
            &self.transform,
            positions_bounds(&self.positions),
            geometry,
            |g| {
                let rgba_at = |i: usize| {
                    let [r, gr, b, a] = self.colormap.color_at(self.values[i]);
                    egui::Rgba::from(Color32::from_rgba_unmultiplied(r, gr, b, a)).to_array()
                };
                for [i0, i1, i2] in
                    expand_triangles(self.mode, self.positions.len(), self.indices.as_deref())
                {
                    let p = [self.positions[i0], self.positions[i1], self.positions[i2]];
                    let normals = match &self.normals {
                        Some(ns) => [ns[i0], ns[i1], ns[i2]],
                        None => [flat_normal(p[0], p[1], p[2]); 3],
                    };
                    g.add_mesh_triangle_rgba(p, [rgba_at(i0), rgba_at(i1), rgba_at(i2)], normals);
                }
            },
        );
    }
}

impl_item3d_transform!(ColormapMesh3D);

/// Build the rotation matrix for a silx `Rotate(angle_deg, x, y, z)`: degrees →
/// radians about the normalized axis. A zero angle or zero axis is the identity
/// (silx's default `(0, (0,0,0))`).
fn rotation_matrix(angle_deg: f32, axis: [f32; 3]) -> Mat4 {
    let a = Vec3::from_array(axis);
    let len = a.length();
    if angle_deg == 0.0 || len == 0.0 {
        return Mat4::IDENTITY;
    }
    let n = a * (1.0 / len);
    mat4_rotate(angle_deg.to_radians(), n.x, n.y, n.z)
}

/// `numpy.linspace(0, 2π, n_seg + 1)`: `n_seg` equal angular segments closing the
/// full turn (the edge angles of a [`_cylindrical_volume_mesh`]).
fn linspace_angles(n_seg: usize) -> Vec<f32> {
    (0..=n_seg)
        .map(|i| std::f32::consts::TAU * i as f32 / n_seg as f32)
        .collect()
}

/// Build the triangle mesh of a rotational volume swept around z — the port of
/// silx `items.mesh._CylindricalVolume._setData`.
///
/// For each angular segment `[angles[i], angles[i+1]]` a 12-vertex / 4-triangle
/// wedge is built (bottom cap, two side triangles, top cap) from the six corners
/// `c1..c6` (centres ±h/2 and the two radial edge points top & bottom), each
/// passed through `rotation`. With `flat_faces` every vertex gets its triangle's
/// geometric normal (faceted, for Box/Hexagon); otherwise the side vertices get
/// radial normals (smooth, for Cylinder) while the caps stay faceted. The wedge
/// set is then replicated and translated to each centre `position`; `color` is
/// one shared colour (`len == 1`) or one per position. Vertex normals reproduce
/// silx's expressions; silx's one degenerate term `(c6−c5)×(c5−c5)` is written as
/// the zero vector it always evaluates to (`c5−c5 = 0`).
fn cylindrical_volume_mesh(
    positions: &[[f32; 3]],
    radius: f32,
    height: f32,
    angles: &[f32],
    color: &[Color32],
    flat_faces: bool,
    rotation: Mat4,
) -> Mesh3D {
    if positions.is_empty() || angles.len() < 2 {
        return Mesh3D::new();
    }
    let n_seg = angles.len() - 1;
    let hz = height / 2.0;
    let edge = |r: f32, a: f32, z: f32| {
        rotation.transform_point(Vec3::new(r * a.cos(), r * a.sin(), z), false)
    };

    // One wedge set (shared by every position), as in silx's `volume`/`normal`.
    let mut wedge_verts: Vec<Vec3> = Vec::with_capacity(n_seg * 12);
    let mut wedge_normals: Vec<Vec3> = Vec::with_capacity(n_seg * 12);
    for i in 0..n_seg {
        let (a0, a1) = (angles[i], angles[i + 1]);
        let c1 = rotation.transform_point(Vec3::new(0.0, 0.0, -hz), false);
        let c2 = edge(radius, a0, -hz);
        let c3 = edge(radius, a1, -hz);
        let c4 = edge(radius, a0, hz);
        let c5 = edge(radius, a1, hz);
        let c6 = rotation.transform_point(Vec3::new(0.0, 0.0, hz), false);
        wedge_verts.extend_from_slice(&[c1, c3, c2, c2, c3, c4, c3, c5, c4, c4, c5, c6]);
        if flat_faces {
            wedge_normals.extend_from_slice(&[
                (c3 - c1).cross(c2 - c1),
                (c2 - c3).cross(c1 - c3),
                (c1 - c2).cross(c3 - c2),
                (c3 - c2).cross(c4 - c2),
                (c4 - c3).cross(c2 - c3),
                (c2 - c4).cross(c3 - c4),
                (c5 - c3).cross(c4 - c3),
                (c4 - c5).cross(c3 - c5),
                (c3 - c4).cross(c5 - c4),
                (c5 - c4).cross(c6 - c4),
                Vec3::new(0.0, 0.0, 0.0), // silx `cross(c6-c5, c5-c5)` ≡ 0
                (c4 - c6).cross(c5 - c6),
            ]);
        } else {
            wedge_normals.extend_from_slice(&[
                (c3 - c1).cross(c2 - c1),
                (c2 - c3).cross(c1 - c3),
                (c1 - c2).cross(c3 - c2),
                c2 - c1,
                c3 - c1,
                c4 - c6,
                c3 - c1,
                c5 - c6,
                c4 - c6,
                (c5 - c4).cross(c6 - c4),
                Vec3::new(0.0, 0.0, 0.0), // silx `cross(c6-c5, c5-c5)` ≡ 0
                (c4 - c6).cross(c5 - c6),
            ]);
        }
    }

    let total = wedge_verts.len() * positions.len();
    let mut out_pos = Vec::with_capacity(total);
    let mut out_norm = Vec::with_capacity(total);
    let mut out_color = Vec::with_capacity(total);
    for (k, &p) in positions.iter().enumerate() {
        let pv = Vec3::from_array(p);
        let color_k = if color.len() == 1 { color[0] } else { color[k] };
        for (v, n) in wedge_verts.iter().zip(&wedge_normals) {
            out_pos.push((*v + pv).to_array());
            out_norm.push(n.to_array());
            out_color.push(color_k);
        }
    }

    Mesh3D::new().with_data(
        &out_pos,
        MeshColor::PerVertex(out_color),
        Some(&out_norm),
        MeshDrawMode::Triangles,
        None,
    )
}

/// True when `color` is one shared colour or exactly one per position (silx
/// asserts `ndim(color) == 1 or len(color) == len(position)`).
fn volume_color_valid(color: &[Color32], n_positions: usize) -> bool {
    color.len() == 1 || color.len() == n_positions
}

/// The centre owning vertex `vertex` of a volume mesh of `n_vertices` vertices
/// split evenly over `positions`.
fn volume_position_at(
    positions: &[[f32; 3]],
    n_vertices: usize,
    vertex: usize,
) -> Option<[f32; 3]> {
    let per_volume = n_vertices.checked_div(positions.len())?;
    positions.get(vertex.checked_div(per_volume)?).copied()
}

/// One or many axis-aligned boxes (silx `items.mesh.Box`), a four-segment
/// `cylindrical_volume_mesh` with faceted faces.
#[derive(Clone, Debug)]
pub struct Box3D {
    size: [f32; 3],
    colors: Vec<Color32>,
    positions: Vec<[f32; 3]>,
    mesh: Mesh3D,
}

impl Default for Box3D {
    fn default() -> Self {
        Self::new()
    }
}

impl Box3D {
    /// A single unit box at the origin, white (silx `Box` defaults).
    pub fn new() -> Self {
        let mut b = Self {
            size: [1.0, 1.0, 1.0],
            colors: vec![Color32::WHITE],
            positions: vec![[0.0, 0.0, 0.0]],
            mesh: Mesh3D::new(),
        };
        b.rebuild((0.0, [0.0, 0.0, 0.0]));
        b
    }

    /// Set box geometry (silx `Box.setData`): `size` (dx, dy, dz), `color` (one
    /// shared or one per box), `positions` (box centres), and `rotation`
    /// `(angle_degrees, axis)`. Returns `false` (unchanged) on an invalid colour
    /// count.
    pub fn set_data(
        &mut self,
        size: [f32; 3],
        color: &[Color32],
        positions: &[[f32; 3]],
        rotation: (f32, [f32; 3]),
    ) -> bool {
        if !volume_color_valid(color, positions.len()) {
            return false;
        }
        self.size = size;
        self.colors = color.to_vec();
        self.positions = positions.to_vec();
        self.rebuild(rotation);
        true
    }

    fn rebuild(&mut self, rotation: (f32, [f32; 3])) {
        let [dx, dy, dz] = self.size;
        // silx Box.setData: four side faces whose edge angles are derived from the
        // box aspect ratio, then shifted by −α/2 so a face aligns with +x.
        let diagonal = (dx * dx + dy * dy).sqrt();
        let alpha = 2.0 * (dy / diagonal).asin();
        let beta = 2.0 * (dx / diagonal).asin();
        let angles: Vec<f32> = [
            0.0,
            alpha,
            alpha + beta,
            alpha + beta + alpha,
            std::f32::consts::TAU,
        ]
        .iter()
        .map(|a| a - 0.5 * alpha)
        .collect();
        // The item transform lives on the inner mesh; carry it across rebuilds.
        let transform = *self.mesh.transform();
        self.mesh = cylindrical_volume_mesh(
            &self.positions,
            diagonal / 2.0,
            dz,
            &angles,
            &self.colors,
            true,
            rotation_matrix(rotation.0, rotation.1),
        );
        *self.mesh.transform_mut() = transform;
    }

    /// Box centre position(s).
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Centre of the volume that owns mesh vertex `vertex` (silx `getPosition`,
    /// the data of a pick: `triangle // (4 * nbFaces)` picks the volume).
    pub fn position_at_vertex(&self, vertex: usize) -> Option<[f32; 3]> {
        volume_position_at(&self.positions, self.mesh.len(), vertex)
    }

    /// Box size (dx, dy, dz).
    pub fn size(&self) -> [f32; 3] {
        self.size
    }

    /// Box colour(s).
    pub fn colors(&self) -> &[Color32] {
        &self.colors
    }

    /// Axis-aligned bounds `(min, max)` of the box mesh (through the item's
    /// transform), or `None` when empty.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.bounds()
    }

    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.raw_bounds()
    }

    /// Append the box triangles to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        self.mesh.append_to(geometry);
    }

    /// The item's transform stack (silx `DataItem3D` transforms,
    /// `items/core.py:288-315`), delegated to the underlying mesh so bounds
    /// and geometry follow it by construction.
    pub fn transform(&self) -> &Item3DTransform {
        self.mesh.transform()
    }

    /// Mutable access to the transform stack (silx setters,
    /// `items/core.py:335-485`).
    pub fn transform_mut(&mut self) -> &mut Item3DTransform {
        self.mesh.transform_mut()
    }
}

/// One or many cylinders (silx `items.mesh.Cylinder`), an `nb_faces`-segment
/// `cylindrical_volume_mesh` with smooth (radial-normal) sides.
#[derive(Clone, Debug)]
pub struct Cylinder3D {
    radius: f32,
    height: f32,
    nb_faces: usize,
    colors: Vec<Color32>,
    positions: Vec<[f32; 3]>,
    mesh: Mesh3D,
}

impl Default for Cylinder3D {
    fn default() -> Self {
        Self::new()
    }
}

impl Cylinder3D {
    /// A single unit cylinder at the origin (radius 1, height 1, 20 faces, white).
    pub fn new() -> Self {
        let mut c = Self {
            radius: 1.0,
            height: 1.0,
            nb_faces: 20,
            colors: vec![Color32::WHITE],
            positions: vec![[0.0, 0.0, 0.0]],
            mesh: Mesh3D::new(),
        };
        c.rebuild((0.0, [0.0, 0.0, 0.0]));
        c
    }

    /// Set cylinder geometry (silx `Cylinder.setData`): `radius`, `height`,
    /// `color` (one shared or one per cylinder), `nb_faces` (≥3 for a closed
    /// surface), `positions` (centres), `rotation` `(angle_degrees, axis)`.
    /// Returns `false` (unchanged) on an invalid colour count.
    pub fn set_data(
        &mut self,
        radius: f32,
        height: f32,
        color: &[Color32],
        nb_faces: usize,
        positions: &[[f32; 3]],
        rotation: (f32, [f32; 3]),
    ) -> bool {
        if !volume_color_valid(color, positions.len()) {
            return false;
        }
        self.radius = radius;
        self.height = height;
        self.nb_faces = nb_faces;
        self.colors = color.to_vec();
        self.positions = positions.to_vec();
        self.rebuild(rotation);
        true
    }

    fn rebuild(&mut self, rotation: (f32, [f32; 3])) {
        let angles = linspace_angles(self.nb_faces);
        // The item transform lives on the inner mesh; carry it across rebuilds.
        let transform = *self.mesh.transform();
        self.mesh = cylindrical_volume_mesh(
            &self.positions,
            self.radius,
            self.height,
            &angles,
            &self.colors,
            false,
            rotation_matrix(rotation.0, rotation.1),
        );
        *self.mesh.transform_mut() = transform;
    }

    /// Cylinder centre position(s).
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Centre of the volume that owns mesh vertex `vertex` (silx `getPosition`,
    /// the data of a pick: `triangle // (4 * nbFaces)` picks the volume).
    pub fn position_at_vertex(&self, vertex: usize) -> Option<[f32; 3]> {
        volume_position_at(&self.positions, self.mesh.len(), vertex)
    }

    /// Cylinder radius.
    pub fn radius(&self) -> f32 {
        self.radius
    }

    /// Cylinder height.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Cylinder colour(s).
    pub fn colors(&self) -> &[Color32] {
        &self.colors
    }

    /// Axis-aligned bounds `(min, max)` of the cylinder mesh (through the
    /// item's transform), or `None` if empty.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.bounds()
    }

    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.raw_bounds()
    }

    /// Append the cylinder triangles to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        self.mesh.append_to(geometry);
    }

    /// The item's transform stack (silx `DataItem3D` transforms,
    /// `items/core.py:288-315`), delegated to the underlying mesh so bounds
    /// and geometry follow it by construction.
    pub fn transform(&self) -> &Item3DTransform {
        self.mesh.transform()
    }

    /// Mutable access to the transform stack (silx setters,
    /// `items/core.py:335-485`).
    pub fn transform_mut(&mut self) -> &mut Item3DTransform {
        self.mesh.transform_mut()
    }
}

/// One or many uniform hexagonal prisms (silx `items.mesh.Hexagon`), a
/// six-segment `cylindrical_volume_mesh` with faceted faces.
#[derive(Clone, Debug)]
pub struct Hexagon3D {
    radius: f32,
    height: f32,
    colors: Vec<Color32>,
    positions: Vec<[f32; 3]>,
    mesh: Mesh3D,
}

impl Default for Hexagon3D {
    fn default() -> Self {
        Self::new()
    }
}

impl Hexagon3D {
    /// A single unit hexagonal prism at the origin (radius 1, height 1, white).
    pub fn new() -> Self {
        let mut h = Self {
            radius: 1.0,
            height: 1.0,
            colors: vec![Color32::WHITE],
            positions: vec![[0.0, 0.0, 0.0]],
            mesh: Mesh3D::new(),
        };
        h.rebuild((0.0, [0.0, 0.0, 0.0]));
        h
    }

    /// Set hexagonal-prism geometry (silx `Hexagon.setData`): external `radius`,
    /// `height`, `color` (one shared or one per prism), `positions` (centres),
    /// `rotation` `(angle_degrees, axis)`. Returns `false` (unchanged) on an
    /// invalid colour count.
    pub fn set_data(
        &mut self,
        radius: f32,
        height: f32,
        color: &[Color32],
        positions: &[[f32; 3]],
        rotation: (f32, [f32; 3]),
    ) -> bool {
        if !volume_color_valid(color, positions.len()) {
            return false;
        }
        self.radius = radius;
        self.height = height;
        self.colors = color.to_vec();
        self.positions = positions.to_vec();
        self.rebuild(rotation);
        true
    }

    fn rebuild(&mut self, rotation: (f32, [f32; 3])) {
        // silx Hexagon.setData: angles = linspace(0, 2π, 7) → six faces.
        let angles = linspace_angles(6);
        // The item transform lives on the inner mesh; carry it across rebuilds.
        let transform = *self.mesh.transform();
        self.mesh = cylindrical_volume_mesh(
            &self.positions,
            self.radius,
            self.height,
            &angles,
            &self.colors,
            true,
            rotation_matrix(rotation.0, rotation.1),
        );
        *self.mesh.transform_mut() = transform;
    }

    /// Prism centre position(s).
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// Centre of the volume that owns mesh vertex `vertex` (silx `getPosition`,
    /// the data of a pick: `triangle // (4 * nbFaces)` picks the volume).
    pub fn position_at_vertex(&self, vertex: usize) -> Option<[f32; 3]> {
        volume_position_at(&self.positions, self.mesh.len(), vertex)
    }

    /// Prism external radius.
    pub fn radius(&self) -> f32 {
        self.radius
    }

    /// Prism height.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Prism colour(s).
    pub fn colors(&self) -> &[Color32] {
        &self.colors
    }

    /// Axis-aligned bounds `(min, max)` of the prism mesh (through the item's
    /// transform), or `None` when empty.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.bounds()
    }

    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.mesh.raw_bounds()
    }

    /// Append the prism triangles to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        self.mesh.append_to(geometry);
    }

    /// The item's transform stack (silx `DataItem3D` transforms,
    /// `items/core.py:288-315`), delegated to the underlying mesh so bounds
    /// and geometry follow it by construction.
    pub fn transform(&self) -> &Item3DTransform {
        self.mesh.transform()
    }

    /// Mutable access to the transform stack (silx setters,
    /// `items/core.py:335-485`).
    pub fn transform_mut(&mut self) -> &mut Item3DTransform {
        self.mesh.transform_mut()
    }
}

/// Premultiplied-linear RGBA8 for a [`Color32`] — the image-layer pixel format
/// (same linear/premultiplied convention as the geometry colour path, so an
/// image's sampled colour matches a triangle of the same `Color32`).
fn premul_linear_rgba8(c: Color32) -> [u8; 4] {
    let [r, g, b, a] = egui::Rgba::from(c).to_array();
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        (a * 255.0).round() as u8,
    ]
}

/// World bounds `(min, max)` of an image quad of `width × height` pixels at
/// `origin` with per-pixel `scale`, in the `z = origin.z` plane, or `None` when
/// empty.
fn image_bounds(
    width: usize,
    height: usize,
    origin: [f32; 3],
    scale: [f32; 2],
) -> Option<(Vec3, Vec3)> {
    if width == 0 || height == 0 {
        return None;
    }
    let min = Vec3::from_array(origin);
    let max = Vec3::new(
        origin[0] + width as f32 * scale[0],
        origin[1] + height as f32 * scale[1],
        origin[2],
    );
    Some((min, max))
}

/// A 2D scalar image displayed as a flat colormapped quad (silx
/// `plot3d.items.ImageData`). The data is a row-major `width × height` array;
/// each pixel is coloured through a [`Colormap`] (CPU [`Colormap::color_at`], as
/// for the other colormapped 3D items) into one image-layer texture.
#[derive(Clone, Debug)]
pub struct ImageData3D {
    data: Vec<f64>,
    width: usize,
    height: usize,
    colormap: Colormap,
    origin: [f32; 3],
    scale: [f32; 2],
    interpolation: ImageInterpolation,
    transform: Item3DTransform,
}

impl Default for ImageData3D {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageData3D {
    /// The pixel values, row-major (silx `ImageData.getData`).
    pub fn data(&self) -> &[f64] {
        &self.data
    }

    /// World position of the image's first pixel corner.
    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    /// World size of one pixel along x and y.
    pub fn scale(&self) -> [f32; 2] {
        self.scale
    }

    /// The sampling mode (silx `getInterpolation`).
    pub fn interpolation(&self) -> ImageInterpolation {
        self.interpolation
    }

    /// An empty image with silx defaults: gray over `[0, 1]`, origin `(0,0,0)`,
    /// unit pixel scale, nearest sampling.
    pub fn new() -> Self {
        Self {
            data: Vec::new(),
            width: 0,
            height: 0,
            colormap: Colormap::autoscale(ColormapName::Gray),
            origin: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0],
            interpolation: ImageInterpolation::Nearest,
            transform: Item3DTransform::default(),
        }
    }

    /// Set the scalar image data (silx `ImageData.setData`), row-major. Returns
    /// `false` (unchanged) when `data.len() != width * height`.
    pub fn set_data(&mut self, data: &[f64], width: usize, height: usize) -> bool {
        if data.len() != width * height {
            return false;
        }
        self.data = data.to_vec();
        self.width = width;
        self.height = height;
        self.resolve_colormap();
        true
    }

    /// Builder form of [`set_data`](Self::set_data).
    pub fn with_data(mut self, data: &[f64], width: usize, height: usize) -> Self {
        self.set_data(data, width, height);
        self
    }

    /// Set the colormap. An autoscale colormap immediately resolves its range to
    /// the current data.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.resolve_colormap();
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.set_colormap(colormap);
        self
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Refresh the colormap's autoscale bounds from the current data (silx
    /// `_syncSceneColormap`); a no-op for a pinned colormap.
    fn resolve_colormap(&mut self) {
        self.colormap = self.colormap.resolve(&self.data);
    }

    /// Fit the colormap's value range to the current data with `mode`, returning
    /// the new `(vmin, vmax)`.
    pub fn autoscale_colormap(&mut self) -> (f64, f64) {
        let (vmin, vmax) = self.colormap.autoscale_range(&self.data);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// Set the world position of pixel-corner `(0, 0)`.
    pub fn set_origin(&mut self, origin: [f32; 3]) {
        self.origin = origin;
    }

    /// Builder form of [`set_origin`](Self::set_origin).
    pub fn with_origin(mut self, origin: [f32; 3]) -> Self {
        self.origin = origin;
        self
    }

    /// Set the world size of one pixel along x and y.
    pub fn set_scale(&mut self, scale: [f32; 2]) {
        self.scale = scale;
    }

    /// Builder form of [`set_scale`](Self::set_scale).
    pub fn with_scale(mut self, scale: [f32; 2]) -> Self {
        self.scale = scale;
        self
    }

    /// Set the texture filtering.
    pub fn set_interpolation(&mut self, interpolation: ImageInterpolation) {
        self.interpolation = interpolation;
    }

    /// Builder form of [`set_interpolation`](Self::set_interpolation).
    pub fn with_interpolation(mut self, interpolation: ImageInterpolation) -> Self {
        self.interpolation = interpolation;
        self
    }

    /// Image dimensions `(width, height)` in pixels.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// True when there is no image data.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// World bounds `(min, max)` of the image quad through the item's
    /// transform (silx `DataItem3D` bounds, `transformed=True`), or `None`
    /// when empty.
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        image_bounds(self.width, self.height, self.origin, self.scale)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this image as a colormapped layer to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.is_empty() {
            return;
        }
        let raw_bounds = image_bounds(self.width, self.height, self.origin, self.scale);
        append_with_transform(&self.transform, raw_bounds, geometry, |g| {
            let mut pixels = Vec::with_capacity(self.data.len() * 4);
            for &v in &self.data {
                let [r, gr, b, a] = self.colormap.color_at(v);
                pixels.extend_from_slice(&premul_linear_rgba8(Color32::from_rgba_unmultiplied(
                    r, gr, b, a,
                )));
            }
            g.add_image_layer(Scene3dImageLayer {
                pixels,
                width: self.width as u32,
                height: self.height as u32,
                origin: self.origin,
                scale: self.scale,
                interpolation: self.interpolation,
            });
        });
    }
}

impl_item3d_transform!(ImageData3D);

/// A 2D RGB(A) image displayed as a flat quad (silx `plot3d.items.ImageRgba`).
/// Pixels are given directly as [`Color32`] (row-major); no colormap.
#[derive(Clone, Debug)]
pub struct ImageRgba3D {
    pixels: Vec<Color32>,
    width: usize,
    height: usize,
    origin: [f32; 3],
    scale: [f32; 2],
    interpolation: ImageInterpolation,
    transform: Item3DTransform,
}

impl Default for ImageRgba3D {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageRgba3D {
    /// An empty RGBA image with silx defaults: origin `(0,0,0)`, unit pixel scale,
    /// nearest sampling.
    pub fn new() -> Self {
        Self {
            pixels: Vec::new(),
            width: 0,
            height: 0,
            origin: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0],
            interpolation: ImageInterpolation::Nearest,
            transform: Item3DTransform::default(),
        }
    }

    /// Set the RGBA image data (silx `ImageRgba.setData`), row-major. Returns
    /// `false` (unchanged) when `pixels.len() != width * height`.
    pub fn set_data(&mut self, pixels: &[Color32], width: usize, height: usize) -> bool {
        if pixels.len() != width * height {
            return false;
        }
        self.pixels = pixels.to_vec();
        self.width = width;
        self.height = height;
        true
    }

    /// Builder form of [`set_data`](Self::set_data).
    pub fn with_data(mut self, pixels: &[Color32], width: usize, height: usize) -> Self {
        self.set_data(pixels, width, height);
        self
    }

    /// Set the world position of pixel-corner `(0, 0)`.
    pub fn set_origin(&mut self, origin: [f32; 3]) {
        self.origin = origin;
    }

    /// Builder form of [`set_origin`](Self::set_origin).
    pub fn with_origin(mut self, origin: [f32; 3]) -> Self {
        self.origin = origin;
        self
    }

    /// Set the world size of one pixel along x and y.
    pub fn set_scale(&mut self, scale: [f32; 2]) {
        self.scale = scale;
    }

    /// Builder form of [`set_scale`](Self::set_scale).
    pub fn with_scale(mut self, scale: [f32; 2]) -> Self {
        self.scale = scale;
        self
    }

    /// The texture filtering (silx `getInterpolation`).
    pub fn interpolation(&self) -> ImageInterpolation {
        self.interpolation
    }

    /// Set the texture filtering.
    pub fn set_interpolation(&mut self, interpolation: ImageInterpolation) {
        self.interpolation = interpolation;
    }

    /// Builder form of [`set_interpolation`](Self::set_interpolation).
    pub fn with_interpolation(mut self, interpolation: ImageInterpolation) -> Self {
        self.interpolation = interpolation;
        self
    }

    /// The pixel at `(row, col)` (silx `_Image._pickFull` data).
    pub fn pixel(&self, row: usize, col: usize) -> Option<Color32> {
        (col < self.width && row < self.height).then(|| self.pixels[row * self.width + col])
    }

    /// Image dimensions `(width, height)` in pixels.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// True when there is no image data.
    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }

    /// World bounds `(min, max)` of the image quad through the item's
    /// transform (silx `DataItem3D` bounds, `transformed=True`), or `None`
    /// when empty.
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        image_bounds(self.width, self.height, self.origin, self.scale)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append this image as an RGBA layer to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.is_empty() {
            return;
        }
        let raw_bounds = image_bounds(self.width, self.height, self.origin, self.scale);
        append_with_transform(&self.transform, raw_bounds, geometry, |g| {
            let mut pixels = Vec::with_capacity(self.pixels.len() * 4);
            for &c in &self.pixels {
                pixels.extend_from_slice(&premul_linear_rgba8(c));
            }
            g.add_image_layer(Scene3dImageLayer {
                pixels,
                width: self.width as u32,
                height: self.height as u32,
                origin: self.origin,
                scale: self.scale,
                interpolation: self.interpolation,
            });
        });
    }
}

impl_item3d_transform!(ImageRgba3D);

/// Nearest-neighbour source index for destination index `i` of `dst_len`, onto a
/// source axis of `src_len` (the silx height-map resample, `floor(i·src/dst)`),
/// clamped into range.
fn nearest_src_index(i: usize, dst_len: usize, src_len: usize) -> usize {
    ((i as f64 * src_len as f64 / dst_len as f64).floor() as usize).min(src_len.saturating_sub(1))
}

/// World bounds `(min, max)` of a height-field point grid: x ∈ [0, width−1],
/// y ∈ [0, height−1], z over the height values. `None` when empty.
fn height_grid_bounds(heights: &[f32], width: usize, height: usize) -> Option<(Vec3, Vec3)> {
    if heights.is_empty() || width == 0 || height == 0 {
        return None;
    }
    let mut zmin = f32::INFINITY;
    let mut zmax = f32::NEG_INFINITY;
    for &z in heights {
        zmin = zmin.min(z);
        zmax = zmax.max(z);
    }
    Some((
        Vec3::new(0.0, 0.0, zmin),
        Vec3::new((width - 1) as f32, (height - 1) as f32, zmax),
    ))
}

/// A 2D height field coloured by a colormapped dataset (silx
/// `plot3d.items.HeightMapData`). Each height-field pixel `(row, col)` becomes a
/// square point at world `(col, row, height)`, coloured through a [`Colormap`]
/// over the (separately set) `colormapped` data — silx renders height maps as a
/// set of size-1 `'s'` points, so this reuses the point-sprite path directly.
///
/// When the colormapped data and the height field differ in size the data is
/// nearest-neighbour resampled to the height grid. (silx's resample indexes the
/// *column* axis by the field *height* — image.py:318 — which mis-samples
/// non-square data; this port indexes the column by the field *width*, the
/// evident intent. For equal-sized data the two agree.)
#[derive(Clone, Debug)]
pub struct HeightMapData {
    heights: Vec<f32>,
    h_width: usize,
    h_height: usize,
    values: Vec<f64>,
    v_width: usize,
    v_height: usize,
    colormap: Colormap,
    transform: Item3DTransform,
}

impl Default for HeightMapData {
    fn default() -> Self {
        Self::new()
    }
}

impl HeightMapData {
    /// The height grid, row-major (silx `HeightMapData.getData`).
    pub fn height_data(&self) -> &[f32] {
        &self.heights
    }

    /// The value grid driving the colormap, row-major.
    pub fn value_data(&self) -> &[f64] {
        &self.values
    }

    /// An empty height map with gray over `[0, 1]`.
    pub fn new() -> Self {
        Self {
            heights: Vec::new(),
            h_width: 0,
            h_height: 0,
            values: Vec::new(),
            v_width: 0,
            v_height: 0,
            colormap: Colormap::autoscale(ColormapName::Gray),
            transform: Item3DTransform::default(),
        }
    }

    /// Set the height field (silx `_HeightMap.setData`), row-major. Returns `false`
    /// (unchanged) when `heights.len() != width * height`.
    pub fn set_data(&mut self, heights: &[f32], width: usize, height: usize) -> bool {
        if heights.len() != width * height {
            return false;
        }
        self.heights = heights.to_vec();
        self.h_width = width;
        self.h_height = height;
        true
    }

    /// Builder form of [`set_data`](Self::set_data).
    pub fn with_data(mut self, heights: &[f32], width: usize, height: usize) -> Self {
        self.set_data(heights, width, height);
        self
    }

    /// Set the colormapped data (silx `HeightMapData.setColormappedData`),
    /// row-major. May differ in size from the height field (nearest-neighbour
    /// resampled). Returns `false` when `data.len() != width * height`.
    pub fn set_colormapped_data(&mut self, data: &[f64], width: usize, height: usize) -> bool {
        if data.len() != width * height {
            return false;
        }
        self.values = data.to_vec();
        self.v_width = width;
        self.v_height = height;
        self.resolve_colormap();
        true
    }

    /// Builder form of [`set_colormapped_data`](Self::set_colormapped_data).
    pub fn with_colormapped_data(mut self, data: &[f64], width: usize, height: usize) -> Self {
        self.set_colormapped_data(data, width, height);
        self
    }

    /// Set the colormap. An autoscale colormap immediately resolves its range to
    /// the current colormapped data.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.resolve_colormap();
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.set_colormap(colormap);
        self
    }

    /// Refresh the colormap's autoscale bounds from the current colormapped data
    /// (silx `_syncSceneColormap`); a no-op for a pinned colormap.
    fn resolve_colormap(&mut self) {
        self.colormap = self.colormap.resolve(&self.values);
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Fit the colormap's value range to the colormapped data with `mode`.
    pub fn autoscale_colormap(&mut self) -> (f64, f64) {
        let (vmin, vmax) = self.colormap.autoscale_range(&self.values);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// The colormapped value drawn at height-field pixel `(row, col)`, after
    /// the nearest-neighbour resample onto the height grid.
    pub fn value_at_pixel(&self, row: usize, col: usize) -> Option<f64> {
        if col >= self.h_width || row >= self.h_height || self.values.is_empty() {
            return None;
        }
        let vr = nearest_src_index(row, self.h_height, self.v_height);
        let vc = nearest_src_index(col, self.h_width, self.v_width);
        self.values.get(vr * self.v_width + vc).copied()
    }

    /// Height-field dimensions `(width, height)`.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.h_width, self.h_height)
    }

    /// True when nothing would be drawn (no height field or no colour data).
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty() || self.values.is_empty()
    }

    /// World bounds `(min, max)` of the height-field point grid through the
    /// item's transform (silx `DataItem3D` bounds, `transformed=True`), or
    /// `None` when the height field is empty (independent of whether colour
    /// data is set).
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        height_grid_bounds(&self.heights, self.h_width, self.h_height)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append the height field as colormapped square points to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.is_empty() {
            return;
        }
        let raw_bounds = height_grid_bounds(&self.heights, self.h_width, self.h_height);
        append_with_transform(&self.transform, raw_bounds, geometry, |g| {
            for row in 0..self.h_height {
                let vr = nearest_src_index(row, self.h_height, self.v_height);
                for col in 0..self.h_width {
                    let vc = nearest_src_index(col, self.h_width, self.v_width);
                    let z = self.heights[row * self.h_width + col];
                    let [r, gr, b, a] = self.colormap.color_at(self.values[vr * self.v_width + vc]);
                    g.add_point_picked(
                        [col as f32, row as f32, z],
                        Color32::from_rgba_unmultiplied(r, gr, b, a),
                        1.0,
                        PointMarker::Square,
                        HEIGHT_MAP_PICK_PX,
                    );
                }
            }
        });
    }
}

impl_item3d_transform!(HeightMapData);

/// A 2D height field coloured by an RGB(A) image (silx
/// `plot3d.items.HeightMapRGBA`). Like [`HeightMapData`] but each square point is
/// coloured directly by the (separately set, nearest-neighbour resampled) image
/// pixel rather than through a colormap.
#[derive(Clone, Debug)]
pub struct HeightMapRGBA {
    heights: Vec<f32>,
    h_width: usize,
    h_height: usize,
    colors: Vec<Color32>,
    c_width: usize,
    c_height: usize,
    transform: Item3DTransform,
}

impl Default for HeightMapRGBA {
    fn default() -> Self {
        Self::new()
    }
}

impl HeightMapRGBA {
    /// An empty RGBA height map.
    pub fn new() -> Self {
        Self {
            heights: Vec::new(),
            h_width: 0,
            h_height: 0,
            colors: Vec::new(),
            c_width: 0,
            c_height: 0,
            transform: Item3DTransform::default(),
        }
    }

    /// Set the height field (silx `_HeightMap.setData`), row-major. Returns `false`
    /// (unchanged) when `heights.len() != width * height`.
    pub fn set_data(&mut self, heights: &[f32], width: usize, height: usize) -> bool {
        if heights.len() != width * height {
            return false;
        }
        self.heights = heights.to_vec();
        self.h_width = width;
        self.h_height = height;
        true
    }

    /// Builder form of [`set_data`](Self::set_data).
    pub fn with_data(mut self, heights: &[f32], width: usize, height: usize) -> Self {
        self.set_data(heights, width, height);
        self
    }

    /// Set the RGB(A) image (silx `HeightMapRGBA.setColorData`), row-major. May
    /// differ in size from the height field (nearest-neighbour resampled, by width
    /// for the column axis — see [`HeightMapData`]). Returns `false` when
    /// `colors.len() != width * height`.
    pub fn set_color_data(&mut self, colors: &[Color32], width: usize, height: usize) -> bool {
        if colors.len() != width * height {
            return false;
        }
        self.colors = colors.to_vec();
        self.c_width = width;
        self.c_height = height;
        true
    }

    /// Builder form of [`set_color_data`](Self::set_color_data).
    pub fn with_color_data(mut self, colors: &[Color32], width: usize, height: usize) -> Self {
        self.set_color_data(colors, width, height);
        self
    }

    /// The colour drawn at height-field pixel `(row, col)`, after the
    /// nearest-neighbour resample onto the height grid.
    pub fn color_at_pixel(&self, row: usize, col: usize) -> Option<Color32> {
        if col >= self.h_width || row >= self.h_height || self.colors.is_empty() {
            return None;
        }
        let cr = nearest_src_index(row, self.h_height, self.c_height);
        let cc = nearest_src_index(col, self.h_width, self.c_width);
        self.colors.get(cr * self.c_width + cc).copied()
    }

    /// Height-field dimensions `(width, height)`.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.h_width, self.h_height)
    }

    /// True when nothing would be drawn (no height field or no colour image).
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty() || self.colors.is_empty()
    }

    /// World bounds `(min, max)` of the height-field point grid through the
    /// item's transform (silx `DataItem3D` bounds, `transformed=True`), or
    /// `None` when the height field is empty.
    /// Untransformed data bounds (before the item's transform stack).
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        height_grid_bounds(&self.heights, self.h_width, self.h_height)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Append the height field as RGBA square points to `geometry`.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.is_empty() {
            return;
        }
        let raw_bounds = height_grid_bounds(&self.heights, self.h_width, self.h_height);
        append_with_transform(&self.transform, raw_bounds, geometry, |g| {
            for row in 0..self.h_height {
                let cr = nearest_src_index(row, self.h_height, self.c_height);
                for col in 0..self.h_width {
                    let cc = nearest_src_index(col, self.h_width, self.c_width);
                    let z = self.heights[row * self.h_width + col];
                    let color = self.colors[cr * self.c_width + cc];
                    g.add_point_picked(
                        [col as f32, row as f32, z],
                        color,
                        1.0,
                        PointMarker::Square,
                        HEIGHT_MAP_PICK_PX,
                    );
                }
            }
        });
    }
}

impl_item3d_transform!(HeightMapRGBA);

/// silx's default isosurface colour `#FFD700FF` (gold), `Isosurface.__init__`.
pub const DEFAULT_ISOSURFACE_COLOR: Color32 = Color32::from_rgb(0xFF, 0xD7, 0x00);

/// silx's documented default auto-level: `mean(data) + std(data)` over the finite
/// samples (`volume.py` `setAutoLevelFunction` example, the value
/// `ScalarFieldView` seeds its first isosurface with). Returns NaN when there are
/// no finite samples.
pub fn mean_plus_std(data: &[f32]) -> f32 {
    let finite: Vec<f64> = data
        .iter()
        .filter(|v| v.is_finite())
        .map(|&v| v as f64)
        .collect();
    if finite.is_empty() {
        return f32::NAN;
    }
    let n = finite.len() as f64;
    let mean = finite.iter().sum::<f64>() / n;
    let var = finite.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n;
    (mean + var.sqrt()) as f32
}

/// One iso-surface of a [`ScalarField3D`]: an iso-level and a solid colour.
///
/// Port of silx `plot3d.items.volume.Isosurface`. The level is either a fixed
/// value or computed from the parent field by an auto-level function (silx
/// `setAutoLevelFunction`; e.g. [`mean_plus_std`]); the resolved value is stored
/// in `level` and refreshed by the owning [`ScalarField3D`] whenever the data
/// changes. The surface itself is built and emitted by the parent (the data lives
/// there), as a lit solid-colour mesh through the P1.2 mesh path.
#[derive(Clone, Debug)]
pub struct Isosurface {
    level: f32,
    auto: Option<fn(&[f32]) -> f32>,
    color: Color32,
    transform: Item3DTransform,
}

impl Isosurface {
    /// A fixed-level iso-surface in the given colour.
    pub fn new(level: f32, color: Color32) -> Self {
        Self {
            level,
            auto: None,
            color,
            transform: Item3DTransform::default(),
        }
    }

    /// An auto-level iso-surface: `level` is recomputed by `auto(data)` each time
    /// the parent field changes (silx `setAutoLevelFunction`).
    pub fn new_auto(auto: fn(&[f32]) -> f32, color: Color32) -> Self {
        Self {
            level: f32::NAN,
            auto: Some(auto),
            color,
            transform: Item3DTransform::default(),
        }
    }

    /// The resolved iso-level (NaN if an auto-level has not yet been computed
    /// against data).
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Set a fixed iso-level, clearing any auto-level function (silx `setLevel`).
    pub fn set_level(&mut self, level: f32) {
        self.level = level;
        self.auto = None;
    }

    /// Set the auto-level function (silx `setAutoLevelFunction`). Crate-private:
    /// silx recomputes the level at once, which needs the parent's data, so
    /// outside callers go through [`Self::new_auto`] or
    /// `ScalarFieldView::set_isosurface_auto_level`.
    pub(crate) fn set_auto_level(&mut self, auto: fn(&[f32]) -> f32) {
        self.auto = Some(auto);
    }

    /// True when the level is computed by an auto-level function.
    pub fn is_auto_level(&self) -> bool {
        self.auto.is_some()
    }

    /// The auto-level function, if any (silx `getAutoLevelFunction`).
    pub fn auto_level_function(&self) -> Option<fn(&[f32]) -> f32> {
        self.auto
    }

    /// The iso-surface colour.
    pub fn color(&self) -> Color32 {
        self.color
    }

    /// Set the iso-surface colour (silx `setColor`).
    pub fn set_color(&mut self, color: Color32) {
        self.color = color;
    }

    /// Re-resolve an auto-level against `data` (called by the parent on data
    /// change). Fixed levels are left unchanged.
    pub fn resolve(&mut self, data: &[f32]) {
        if let Some(f) = self.auto {
            // silx `_update`: no data leaves an auto level NaN, the function
            // is not called.
            self.level = if data.is_empty() { f32::NAN } else { f(data) };
        }
    }
}

impl SceneItem for Isosurface {
    fn is_data_item(&self) -> bool {
        false
    }
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    fn append_to_parent(&self, parent: &dyn SceneItem, geometry: &mut Scene3dGeometry) {
        let Some(volume) = parent_volume(parent) else {
            return;
        };
        append_solid_isosurface(geometry, volume, self);
    }
    fn parent_changed(&mut self, parent: &dyn SceneItem) {
        if let Some(volume) = parent_volume(parent) {
            self.resolve(&volume.data);
        }
    }
    /// silx draws iso-surfaces from the highest level to the lowest
    /// (`_updateIsosurfaces` sorts by `-level`).
    fn draw_order(&self) -> f32 {
        -self.level
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        None
    }
    fn transform(&self) -> &Item3DTransform {
        &self.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.transform
    }
    fn type_name(&self) -> &'static str {
        "Isosurface"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Default cut-plane grid resolution: the slice is rasterised onto a
/// `resolution × resolution` texture (see [`CutPlane`]).
pub const DEFAULT_CUT_PLANE_RESOLUTION: usize = 256;

/// A colormapped cutting plane through a [`ScalarField3D`] (silx
/// `plot3d.items.volume.CutPlane`). It carries only presentation state — the
/// plane geometry, the [`Colormap`], the sampling [`ImageInterpolation`], and a
/// visibility flag — and reads the field samples from its owning `ScalarField3D`
/// (silx wires the data with `copy=False`; the data has one owner). Hidden by
/// default, matching silx (`ScalarField3D` creates its cut plane with
/// `setVisible(False)`).
///
/// Rendering (built by the owner in [`ScalarField3D::append_to`]): the plane is
/// intersected with the volume box `(0,0,0)..(width,height,depth)` to get the
/// contour polygon ([`box_plane_intersect`]); the slice is sampled on a
/// `resolution × resolution` grid in the plane, each sample coloured through the
/// colormap (CPU [`Colormap::color_at`], as the other 3D items), and the polygon
/// is fan-triangulated and emitted as one [`Scene3dTexturedMesh`].
///
/// Documented simplification: silx samples the 3D data texture per fragment
/// (continuous); this port rasterises the slice onto a 2D grid texture, so the
/// slice sharpness is bounded by `resolution` (the same CPU-colormap deviation as
/// P1.1–P2.1). The CPU sampler matches silx's texture convention — voxel centre
/// `(ix,iy,iz)` sits at world `(ix+0.5, iy+0.5, iz+0.5)` — with clamp-to-edge
/// outside the box; `interpolation` selects nearest vs trilinear sampling and is
/// also applied to the 2D texture.
#[derive(Clone, Debug)]
pub struct CutPlane {
    plane: Plane,
    colormap: Colormap,
    interpolation: ImageInterpolation,
    resolution: usize,
    /// Required by [`SceneItem`]; a child is drawn through its parent's
    /// transform stack, so this stays identity.
    transform: Item3DTransform,
    /// Colour of the plane/box intersection contour (silx `PlaneInGroup` line
    /// colour, `primitives.py:1008` — default white `(1., 1., 1., 1.)`).
    stroke_color: Color32,
    /// Whether the contour is drawn (silx `PlaneInGroup.strokeVisible`,
    /// default `True`, `primitives.py:1010`).
    stroke_visible: bool,
    /// Whether samples at/below the colormap minimum are drawn (silx
    /// `CutPlane.getDisplayValuesBelowMin`, `volume.py:134-150`, default `True`).
    /// When `false`, silx's colormap GLSL runs `if (value == 0.) { discard; }`
    /// after normalization (`function.py:462-466, 516-520`), punching every texel
    /// whose normalized value clamps to 0 (raw ≤ vmin) out of the slice.
    display_values_below_min: bool,
}

impl Default for CutPlane {
    fn default() -> Self {
        Self::new()
    }
}

impl CutPlane {
    /// A hidden cut plane with silx defaults: normal `(0, 1, 0)` through the
    /// origin, the gray autoscale colormap, nearest interpolation, and a visible
    /// white contour stroke. The range autoscales to the volume when the owning
    /// [`ScalarField3D`] sets data (silx `ScalarFieldView` re-autoscales the
    /// cut-plane colormap on `_updateData`).
    pub fn new() -> Self {
        Self {
            plane: Plane::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
            colormap: Colormap::autoscale(ColormapName::Gray),
            interpolation: ImageInterpolation::Nearest,
            resolution: DEFAULT_CUT_PLANE_RESOLUTION,
            transform: Item3DTransform::default(),
            stroke_color: Color32::WHITE,
            stroke_visible: true,
            display_values_below_min: true,
        }
    }

    /// The cutting plane (point + unit normal).
    pub fn plane(&self) -> &Plane {
        &self.plane
    }

    /// Mutable access to the cutting plane (point/normal setters).
    pub fn plane_mut(&mut self) -> &mut Plane {
        &mut self.plane
    }

    /// Set a point the plane passes through (silx `PlaneMixIn.setPoint`).
    pub fn set_point(&mut self, point: Vec3) {
        self.plane.set_point(point);
    }

    /// Set the plane normal; the zero vector leaves the plane unoriented
    /// (silx `PlaneMixIn.setNormal`).
    pub fn set_normal(&mut self, normal: Vec3) {
        self.plane.set_normal(normal);
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap (e.g. to set its value range directly).
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Set the colormap (silx `ColormapMixIn.setColormap`).
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
    }

    /// Builder form of [`set_colormap`](Self::set_colormap).
    pub fn with_colormap(mut self, colormap: Colormap) -> Self {
        self.colormap = colormap;
        self
    }

    /// The texture interpolation (silx `InterpolationMixIn`).
    pub fn interpolation(&self) -> ImageInterpolation {
        self.interpolation
    }

    /// Set the texture interpolation (silx `setInterpolation`).
    pub fn set_interpolation(&mut self, interpolation: ImageInterpolation) {
        self.interpolation = interpolation;
    }

    /// The grid resolution (texels per axis of the slice texture).
    pub fn resolution(&self) -> usize {
        self.resolution
    }

    /// Set the grid resolution (clamped to ≥ 1).
    pub fn set_resolution(&mut self, resolution: usize) {
        self.resolution = resolution.max(1);
    }

    /// The colour of the plane's border stroke — the plane/box intersection
    /// contour (silx `ScalarFieldView.getStrokeColor`,
    /// `ScalarFieldView.py:555-557`).
    pub fn stroke_color(&self) -> Color32 {
        self.stroke_color
    }

    /// Set the colour of the plane's border stroke (silx
    /// `ScalarFieldView.setStrokeColor`, `ScalarFieldView.py:559-570`).
    pub fn set_stroke_color(&mut self, color: Color32) {
        self.stroke_color = color;
    }

    /// Whether the border stroke is drawn (silx `PlaneInGroup.strokeVisible`,
    /// `primitives.py:1047-1050`).
    pub fn is_stroke_visible(&self) -> bool {
        self.stroke_visible
    }

    /// Show or hide the border stroke (silx `PlaneInGroup.strokeVisible`
    /// setter, `primitives.py:1052-1056`).
    pub fn set_stroke_visible(&mut self, visible: bool) {
        self.stroke_visible = visible;
    }

    /// Whether samples at/below the colormap minimum are drawn (silx
    /// `CutPlane.getDisplayValuesBelowMin`, `volume.py:134-141`, default `True`).
    pub fn display_values_below_min(&self) -> bool {
        self.display_values_below_min
    }

    /// Show or hide samples at/below the colormap minimum (silx
    /// `CutPlane.setDisplayValuesBelowMin`, `volume.py:143-150`). When `false`,
    /// texels whose normalized value clamps to 0 (raw ≤ vmin) are punched out of
    /// the slice — silx's `discard` mask mode.
    pub fn set_display_values_below_min(&mut self, display: bool) {
        self.display_values_below_min = display;
    }
}

/// An orthonormal in-plane basis `(e1, e2)` for the plane with unit `normal`:
/// `e1 ⟂ normal`, `e2 = normal × e1`. The seed axis is whichever of x/y is least
/// aligned with `normal`, so the cross product never collapses.
fn plane_basis(normal: Vec3) -> (Vec3, Vec3) {
    let seed = if normal.x.abs() < 0.9 {
        Vec3::new(1.0, 0.0, 0.0)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    let e1 = normal.cross(seed).normalized();
    let e2 = normal.cross(e1).normalized();
    (e1, e2)
}

/// Sample the `(depth, height, width)` field (`zyx`, `width` contiguous) at world
/// point `p`, following silx's texture convention: voxel centre `(ix,iy,iz)` is
/// at world `(ix+0.5, iy+0.5, iz+0.5)`, and coordinates clamp to the edge voxel
/// outside the box. `Nearest` rounds to the nearest voxel; `Linear` trilinearly
/// interpolates the eight surrounding voxels.
fn sample_field_value(
    data: &[f32],
    depth: usize,
    height: usize,
    width: usize,
    p: Vec3,
    interpolation: ImageInterpolation,
) -> f32 {
    let idx = |ix: usize, iy: usize, iz: usize| data[(iz * height + iy) * width + ix];
    // World → continuous voxel coordinate (voxel centre at integer position).
    let (fx, fy, fz) = (p.x - 0.5, p.y - 0.5, p.z - 0.5);
    match interpolation {
        ImageInterpolation::Nearest => {
            let clamp = |f: f32, n: usize| (f.round().max(0.0) as usize).min(n - 1);
            idx(clamp(fx, width), clamp(fy, height), clamp(fz, depth))
        }
        ImageInterpolation::Linear => {
            // Clamp the centre coordinate to [0, n-1] (clamp-to-edge), then
            // interpolate towards the next voxel.
            let lo = |f: f32, n: usize| -> (usize, usize, f32) {
                let c = f.clamp(0.0, (n - 1) as f32);
                let i0 = c.floor() as usize;
                let i1 = (i0 + 1).min(n - 1);
                (i0, i1, c - i0 as f32)
            };
            let (x0, x1, dx) = lo(fx, width);
            let (y0, y1, dy) = lo(fy, height);
            let (z0, z1, dz) = lo(fz, depth);
            let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let c00 = lerp(idx(x0, y0, z0), idx(x1, y0, z0), dx);
            let c10 = lerp(idx(x0, y1, z0), idx(x1, y1, z0), dx);
            let c01 = lerp(idx(x0, y0, z1), idx(x1, y0, z1), dx);
            let c11 = lerp(idx(x0, y1, z1), idx(x1, y1, z1), dx);
            lerp(lerp(c00, c10, dy), lerp(c01, c11, dy), dz)
        }
    }
}

/// Build the cut-plane textured mesh for `cut_plane` over the `(depth, height,
/// width)` field, or `None` when the plane does not slice the volume (fewer than
/// three contour vertices) or the field is empty. The single owner of the
/// cut-plane geometry, called from [`ScalarField3D::append_to`].
fn build_cut_plane_mesh(
    data: &[f32],
    depth: usize,
    height: usize,
    width: usize,
    cut_plane: &CutPlane,
) -> Option<Scene3dTexturedMesh> {
    if data.is_empty() {
        return None;
    }
    let normal = cut_plane.plane.normal();
    let bounds = (
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(width as f32, height as f32, depth as f32),
    );
    let contour = box_plane_intersect(bounds, normal, cut_plane.plane.point());
    if contour.len() < 3 {
        return None;
    }

    // Plane-space coordinates (s along e1, t along e2) of every contour vertex,
    // measured from the first vertex.
    let (e1, e2) = plane_basis(normal);
    let origin = contour[0];
    let st: Vec<(f32, f32)> = contour
        .iter()
        .map(|&v| {
            let d = v - origin;
            (d.dot(e1), d.dot(e2))
        })
        .collect();
    let (mut smin, mut smax) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut tmin, mut tmax) = (f32::INFINITY, f32::NEG_INFINITY);
    for &(s, t) in &st {
        smin = smin.min(s);
        smax = smax.max(s);
        tmin = tmin.min(t);
        tmax = tmax.max(t);
    }
    let sspan = (smax - smin).max(f32::MIN_POSITIVE);
    let tspan = (tmax - tmin).max(f32::MIN_POSITIVE);

    // Rasterise the slice onto a res×res grid (row-major, row 0 = t at tmin),
    // colouring each sample through the colormap → premultiplied-linear RGBA8.
    let res = cut_plane.resolution.max(1);
    let mut pixels = Vec::with_capacity(res * res * 4);
    for j in 0..res {
        let t = tmin + (j as f32 + 0.5) / res as f32 * tspan;
        for i in 0..res {
            let s = smin + (i as f32 + 0.5) / res as f32 * sspan;
            let p = origin + e1 * s + e2 * t;
            let value = sample_field_value(data, depth, height, width, p, cut_plane.interpolation);
            // silx's colormap GLSL discards texels whose *normalized* value clamps
            // to 0 (raw ≤ vmin) when displayValuesBelowMin is off — the discard
            // runs after normalization but before the isnan test. Linear NaN
            // stays NaN and takes nancolor; log and sqrt turn NaN into 0.0, so
            // it is discarded (`function.py:462-520`).
            let color = if !cut_plane.display_values_below_min
                && if value.is_nan() {
                    matches!(
                        cut_plane.colormap.normalization,
                        Normalization::Log | Normalization::Sqrt
                    )
                } else {
                    cut_plane.colormap.normalize(value as f64) == 0.0
                } {
                Color32::TRANSPARENT
            } else {
                let [r, g, b, a] = cut_plane.colormap.color_at(value as f64);
                Color32::from_rgba_unmultiplied(r, g, b, a)
            };
            pixels.extend_from_slice(&premul_linear_rgba8(color));
        }
    }

    // Fan-triangulate the contour; each vertex's UV is its plane coordinate
    // normalised to the grid's bounding rect.
    let uv = |k: usize| [(st[k].0 - smin) / sspan, (st[k].1 - tmin) / tspan];
    let mut vertices = Vec::with_capacity((contour.len() - 2) * 3);
    let mut uvs = Vec::with_capacity((contour.len() - 2) * 3);
    for k in 1..contour.len() - 1 {
        for &idx in &[0usize, k, k + 1] {
            vertices.push(contour[idx].to_array());
            uvs.push(uv(idx));
        }
    }
    Some(Scene3dTexturedMesh {
        pixels,
        width: res as u32,
        height: res as u32,
        vertices,
        uvs,
        interpolation: cut_plane.interpolation,
    })
}

/// Re-range an autoscale cut-plane colormap to `data` (silx re-autoscales the
/// cut plane on `_updateData`); a no-op for a pinned colormap or no data.
fn resolve_cut_plane_colormap(cut_plane: &mut CutPlane, data: &[f32]) {
    if data.is_empty() || !cut_plane.colormap.is_autoscale() {
        return;
    }
    let values: Vec<f64> = data.iter().map(|&v| f64::from(v)).collect();
    cut_plane.colormap = cut_plane.colormap.resolve(&values);
}

/// The samples of a scalar volume, `(depth, height, width)` row-major with
/// `width` contiguous, and their data range. The data of a [`ScalarField3D`]
/// and the current projection of a [`ComplexField3D`].
#[derive(Clone, Debug, Default)]
struct Volume {
    data: Vec<f32>,
    depth: usize,
    height: usize,
    width: usize,
    data_range: Option<(f32, f32, f32)>,
}

impl Volume {
    /// Replace the samples; `false` (nothing changed) unless `data` holds
    /// `depth * height * width` samples and every dimension is `>= 2` (silx
    /// asserts `min(shape) >= 2`).
    fn set(&mut self, data: &[f32], depth: usize, height: usize, width: usize) -> bool {
        if depth < 2 || height < 2 || width < 2 || data.len() != depth * height * width {
            return false;
        }
        self.data = data.to_vec();
        self.depth = depth;
        self.height = height;
        self.width = width;
        self.data_range = compute_data_range(&self.data);
        true
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    /// The raw volume box `(0,0,0)..(width,height,depth)` in the voxel frame.
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        if self.data.is_empty() {
            return None;
        }
        Some((
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(self.width as f32, self.height as f32, self.depth as f32),
        ))
    }
}

/// A 3D scalar field on a regular grid, rendered as marching-cubes iso-surfaces.
///
/// Port of silx `plot3d.items.volume.ScalarField3D`. Holds the `(depth, height,
/// width)` field (`zyx`, `width` contiguous) and a list of [`Isosurface`]s. Each
/// iso-surface is extracted with [marching cubes](marching_cubes_isosurface) and
/// emitted as a lit solid-colour mesh; the marching-cubes `(z,y,x)` vertices are
/// mapped to world `(x+0.5, y+0.5, z+0.5)` (and normals `(nz,ny,nx)→(nx,ny,nz)`),
/// reproducing silx's `_isogroup` swap matrix + `Translate(0.5,0.5,0.5)`. The
/// field bounds are the full volume box `(0,0,0)..(width,height,depth)` (silx
/// `BoundedGroup`), independent of any iso-surface extent.
///
/// It also owns one [`CutPlane`] (silx `ScalarField3D` owns a single cut plane),
/// hidden by default; when visible, [`append_to`](Self::append_to) builds its
/// colormapped slice from the field data (the data has one owner, as silx wires
/// the plane with `copy=False`).
#[derive(Clone, Debug)]
pub struct ScalarField3D {
    /// silx `ScalarFieldView._selectedRange`: `((zmin, zmax), (ymin, ymax),
    /// (xmin, xmax))` array indices of the selection box.
    selected_range: Option<[[usize; 2]; 3]>,
    selection_color: Color32,
    volume: Volume,
    transform: Item3DTransform,
}

impl Default for ScalarField3D {
    fn default() -> Self {
        Self::new()
    }
}

impl ScalarField3D {
    /// An empty scalar field with no iso-surfaces and a hidden cut plane.
    pub fn new() -> Self {
        Self {
            selected_range: None,
            selection_color: Color32::WHITE,
            volume: Volume::default(),
            transform: Item3DTransform::default(),
        }
    }

    /// Set the 3D scalar field, `data` row-major as `(depth, height, width)` with
    /// `width` contiguous. Returns `false` (leaving the field unchanged) when
    /// `data.len() != depth*height*width` or any dimension is `< 2` (silx asserts
    /// `min(shape) >= 2`). Setting data re-resolves every auto-level iso-surface.
    pub fn set_data(&mut self, data: &[f32], depth: usize, height: usize, width: usize) -> bool {
        if !self.volume.set(data, depth, height, width) {
            return false;
        }
        // silx re-applies the previous selection so it is clipped to the new
        // array range.
        if let Some([z, y, x]) = self.selected_range {
            self.set_selected_region(
                Some((z[0] as i64, z[1] as i64)),
                Some((y[0] as i64, y[1] as i64)),
                Some((x[0] as i64, x[1] as i64)),
            );
        }
        true
    }

    /// Remove the field data (silx `setData(None)`): no samples, no data
    /// range, no bounds. Iso-surfaces and the cut plane keep their settings.
    pub fn clear_data(&mut self) {
        self.volume.clear();
        self.selected_range = None;
    }

    /// Set the selected region as array-index ranges `(min, max)` per axis,
    /// clipped to the data shape with `min <= max` (silx
    /// `ScalarFieldView.setSelectedRegion`, `ScalarFieldView.py:1416-1470`).
    /// A `None` range takes the whole axis; all three `None` clears the
    /// selection. Without data a selection cannot be built (silx raises), so
    /// nothing changes. Returns whether the selection changed.
    pub fn set_selected_region(
        &mut self,
        z: Option<(i64, i64)>,
        y: Option<(i64, i64)>,
        x: Option<(i64, i64)>,
    ) -> bool {
        let new = if z.is_none() && y.is_none() && x.is_none() {
            None
        } else if self.volume.data.is_empty() {
            return false;
        } else {
            let clip = |r: Option<(i64, i64)>, n: usize| {
                let (a, b) = r.unwrap_or((0, n as i64));
                [
                    a.min(b).max(0) as usize,
                    (a.max(b).min(n as i64)).max(0) as usize,
                ]
            };
            Some([
                clip(z, self.volume.depth),
                clip(y, self.volume.height),
                clip(x, self.volume.width),
            ])
        };
        let changed = new != self.selected_range;
        self.selected_range = new;
        changed
    }

    /// The selected region (silx `getSelectedRegion`), or `None`.
    pub fn selected_region(&self) -> Option<SelectedRegion> {
        let range = self.selected_range?;
        // silx transforms the box with the data group's transforms, which
        // exclude the view's outer scale.
        let mut group = self.transform;
        group.set_outer_scale(1.0, 1.0, 1.0);
        let lo = Vec3::new(range[2][0] as f32, range[1][0] as f32, range[0][0] as f32);
        let hi = Vec3::new(range[2][1] as f32, range[1][1] as f32, range[0][1] as f32);
        let (blo, bhi) = group.transform_bounds(Some((lo, hi)))?;
        Some(SelectedRegion {
            array_range: range,
            data_range: [[blo.x, bhi.x], [blo.y, bhi.y], [blo.z, bhi.z]],
            translation: self.transform.translation(),
            scale: self.transform.scale(),
        })
    }

    /// Colour of the selection box outline (silx `_selectionBox.strokeColor`,
    /// the view's foreground colour).
    pub fn set_selection_color(&mut self, color: Color32) {
        self.selection_color = color;
    }

    /// Builder form of [`set_data`](Self::set_data); inconsistent data leaves the
    /// field empty.
    pub fn with_data(mut self, data: &[f32], depth: usize, height: usize, width: usize) -> Self {
        self.set_data(data, depth, height, width);
        self
    }

    /// Field dimensions `(depth, height, width)`.
    pub fn dimensions(&self) -> (usize, usize, usize) {
        (self.volume.depth, self.volume.height, self.volume.width)
    }

    /// Read-only access to the field samples (`zyx`, `width` contiguous).
    pub fn data(&self) -> &[f32] {
        &self.volume.data
    }

    /// The data range as `(min, min_positive, max)` over finite samples, or
    /// `None` when empty / all non-finite (silx `getDataRange`; `min_positive` is
    /// NaN when no sample is positive).
    pub fn data_range(&self) -> Option<(f32, f32, f32)> {
        self.volume.data_range
    }

    /// True when no field data is set.
    pub fn is_empty(&self) -> bool {
        self.volume.data.is_empty()
    }

    /// The raw volume box `(0,0,0)..(width,height,depth)` in the object (voxel)
    /// frame, or `None` when no data is set.
    pub(crate) fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.volume.raw_bounds()
    }

    /// The volume bounding box through the item's transform (silx
    /// `BoundedGroup` data bounds under the `DataItem3D` transform stack), or
    /// `None` when no data is set.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    /// Map a scene-frame position into the object (voxel) frame: identity fast
    /// path, else through the inverse of the composed item transform. `None`
    /// when the composed matrix is singular (e.g. a zero scale) — nothing is
    /// pickable then.
    pub(crate) fn scene_to_object(&self, p: Vec3) -> Option<Vec3> {
        if self.transform.is_identity() {
            return Some(p);
        }
        let inv = self
            .transform
            .composed_matrix(self.raw_bounds())
            .inverse()?;
        Some(inv.transform_point(p, false))
    }

    /// The field value at `obj` in the object (voxel) frame, sampled with
    /// `interpolation`; `None` outside the volume box. The single box test and
    /// sampler the cut plane's raster and pick share.
    pub(crate) fn value_at_object(
        &self,
        obj: Vec3,
        interpolation: ImageInterpolation,
    ) -> Option<f32> {
        let (min, max) = self.raw_bounds()?;
        if obj.x < min.x
            || obj.y < min.y
            || obj.z < min.z
            || obj.x > max.x
            || obj.y > max.y
            || obj.z > max.z
        {
            return None;
        }
        Some(sample_field_value(
            &self.volume.data,
            self.volume.depth,
            self.volume.height,
            self.volume.width,
            obj,
            interpolation,
        ))
    }

    /// The voxel value a cut-plane pick at scene position `world` reports: silx
    /// `CutPlane._pickFull` returns `int(point)` per axis as the data index (floor
    /// in the voxel frame, no interpolation) and rejects a negative coordinate or
    /// an index past the extent. `None` when the field is empty.
    pub fn cut_plane_value_at(&self, world: Vec3) -> Option<f32> {
        let p = self.scene_to_object(world)?;
        voxel_at(&self.volume.data, self.dimensions(), p, false)
    }

    /// The voxel value an iso-surface pick at scene position `world` reports:
    /// silx `Isosurface._pickFull` returns `round(marching-cubes position)` as
    /// the data index (numpy rounds half to even), and the picking result's data
    /// is the volume at that index — no interpolation. Marching-cubes
    /// coordinates are the scene's minus the `(0.5, 0.5, 0.5)` offset
    /// (`ScalarField3D._isogroup`). `None` when the field is empty or the index
    /// falls outside it.
    pub fn isosurface_value_at(&self, world: Vec3) -> Option<f32> {
        let p = self.scene_to_object(world)?;
        voxel_at(&self.volume.data, self.dimensions(), p, true)
    }

    /// Append every iso-surface's triangles to `geometry`. Iso-surfaces are
    /// emitted from highest level to lowest (silx `_updateIsosurfaces` sorts by
    /// `-level`); a non-finite level or an empty surface is skipped.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        if self.volume.data.is_empty() {
            return;
        }
        append_with_transform(&self.transform, self.raw_bounds(), geometry, |g| {
            self.append_raw(g)
        });
    }

    /// Build the raw (voxel-frame) geometry — see [`Self::append_to`]. The
    /// iso-surface and cut-plane emission is factored into free helpers so
    /// [`ComplexField3D`] can reuse them with per-child mode projections.
    fn append_raw(&self, geometry: &mut Scene3dGeometry) {
        if let Some([z, y, x]) = self.selected_range {
            let lo = [x[0] as f32, y[0] as f32, z[0] as f32];
            let hi = [x[1] as f32, y[1] as f32, z[1] as f32];
            let corner = |i: usize| {
                [
                    if i & 1 == 0 { lo[0] } else { hi[0] },
                    if i & 2 == 0 { lo[1] } else { hi[1] },
                    if i & 4 == 0 { lo[2] } else { hi[2] },
                ]
            };
            for i in 0..8usize {
                for bit in [1usize, 2, 4] {
                    if i & bit == 0 {
                        geometry.add_line(corner(i), corner(i | bit), self.selection_color);
                    }
                }
            }
        }
    }
}

/// The selected region of a [`ScalarField3D`] (silx
/// `ScalarFieldView.SelectedRegion`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectedRegion {
    /// `((zmin, zmax), (ymin, ymax), (xmin, xmax))` array indices.
    pub array_range: [[usize; 2]; 3],
    /// `((xmin, xmax), (ymin, ymax), (zmin, zmax))` in data coordinates: the
    /// bounding box of the selection under the data transform.
    pub data_range: [[f32; 2]; 3],
    /// Offset from array to data coordinates `(ox, oy, oz)`.
    pub translation: Vec3,
    /// Scale from array to data coordinates `(sx, sy, sz)`.
    pub scale: Vec3,
}

/// Map a marching-cubes triangle to world-space vertex positions: each zyx voxel
/// vertex becomes xyz with the 0.5 cell-centre offset (silx `_isogroup`
/// transform).
fn iso_triangle_positions(vertices: &[[f32; 3]], tri: &[u32]) -> [[f32; 3]; 3] {
    [0usize, 1, 2].map(|k| {
        let v = vertices[tri[k] as usize];
        [v[2] + 0.5, v[1] + 0.5, v[0] + 0.5]
    })
}

/// Map a marching-cubes triangle's per-vertex normals from zyx to xyz.
fn iso_triangle_normals(normals: &[[f32; 3]], tri: &[u32]) -> [[f32; 3]; 3] {
    [0usize, 1, 2].map(|k| {
        let nm = normals[tri[k] as usize];
        [nm[2], nm[1], nm[0]]
    })
}

/// The scalar volume a [`ScalarField3D`] or [`ComplexField3D`] (its current
/// mode's projection) hands to its iso-surface and cut-plane children.
fn parent_volume(parent: &dyn SceneItem) -> Option<&Volume> {
    let any = parent.as_any();
    any.downcast_ref::<ScalarField3D>()
        .map(|f| &f.volume)
        .or_else(|| any.downcast_ref::<ComplexField3D>().map(|f| &f.volume))
}

/// Emit one solid iso-surface of `volume` (silx `Isosurface._updateScenePrimitive`):
/// a lit mesh in the iso colour; a non-finite level or an empty surface emits
/// nothing. The tree draws sibling surfaces from the highest level to the lowest
/// (`SceneItem::draw_order`, silx `_updateIsosurfaces` sorts by `-level`).
fn append_solid_isosurface(geometry: &mut Scene3dGeometry, volume: &Volume, iso: &Isosurface) {
    if !iso.level.is_finite() {
        return;
    }
    let Some((vertices, normals, indices)) = marching_cubes_isosurface(
        &volume.data,
        volume.depth,
        volume.height,
        volume.width,
        iso.level,
        true,
    ) else {
        return;
    };
    for tri in indices.as_chunks::<3>().0 {
        let p = iso_triangle_positions(&vertices, tri);
        let n = iso_triangle_normals(&normals, tri);
        geometry.add_mesh_triangle(p, iso.color, n);
    }
}

/// Emit one colormapped iso-surface (silx `ComplexIsosurface` with a colour mode
/// ≠ NONE): the surface geometry is extracted from `geom_data` (the field mode)
/// at `iso`'s level, then each vertex is coloured by trilinearly sampling
/// `color_data` (the iso's own colour mode) and mapping through `iso`'s colormap,
/// with alpha forced to the iso's alpha (silx `mesh.alpha = color[3]`).
/// `geom_data` and `color_data` share the `(depth, height, width)` grid `dims`.
fn append_colormapped_isosurface(
    geometry: &mut Scene3dGeometry,
    geom_data: &[f32],
    color_data: &[f32],
    dims: (usize, usize, usize),
    iso: &ComplexIsosurface,
) {
    let level = iso.level();
    if !level.is_finite() {
        return;
    }
    let (depth, height, width) = dims;
    let Some((vertices, normals, indices)) =
        marching_cubes_isosurface(geom_data, depth, height, width, level, true)
    else {
        return;
    };
    let (colormap, alpha) = (iso.colormap(), iso.alpha());
    for tri in indices.as_chunks::<3>().0 {
        let p = iso_triangle_positions(&vertices, tri);
        let n = iso_triangle_normals(&normals, tri);
        let rgba = [0usize, 1, 2].map(|k| {
            // The colour value is sampled at the surface vertex's voxel location
            // (silx `interp3d(values, vertices, method="linear")`); the world
            // point is the same 0.5-offset xyz used for the geometry.
            let v = vertices[tri[k] as usize];
            let world = Vec3::new(v[2] + 0.5, v[1] + 0.5, v[0] + 0.5);
            let value = sample_field_value(
                color_data,
                depth,
                height,
                width,
                world,
                ImageInterpolation::Linear,
            ) as f64;
            let [r, g, b, _a] = colormap.color_at(value);
            egui::Rgba::from(Color32::from_rgba_unmultiplied(r, g, b, alpha)).to_array()
        });
        geometry.add_mesh_triangle_rgba(p, rgba, n);
    }
}

/// Emit the cut-plane slice (a colormapped textured mesh) and its border stroke
/// for `cut_plane`, sampling the slice from `data`. `raw_bounds` is the field's
/// voxel-frame bounding box, used for the plane/box intersection contour. Shared
/// by [`ScalarField3D`] and [`ComplexField3D`], which passes a different mode's
/// projection as `data` when the cut plane carries its own complex mode (silx
/// `ComplexCutPlane._syncDataWithParent`).
fn append_cut_plane(
    geometry: &mut Scene3dGeometry,
    data: &[f32],
    depth: usize,
    height: usize,
    width: usize,
    cut_plane: &CutPlane,
    raw_bounds: Option<(Vec3, Vec3)>,
) {
    if let Some(mesh) = build_cut_plane_mesh(data, depth, height, width, cut_plane) {
        geometry.add_textured_mesh(mesh);
    }
    // Border stroke: the plane/box intersection contour as a closed line loop
    // (silx PlaneInGroup.contourVertices, primitives.py:1082-1101
    // `boxPlaneIntersect` over the parent data bounds → `Lines(mode="loop")`).
    // Drawn 2px (`PlaneInGroup._width`); the contour is built in the
    // voxel frame like the slice itself.
    if cut_plane.stroke_visible
        && let Some(bounds) = raw_bounds
    {
        let contour =
            box_plane_intersect(bounds, cut_plane.plane.normal(), cut_plane.plane.point());
        if contour.len() >= 3 {
            for (i, &a) in contour.iter().enumerate() {
                let b = contour[(i + 1) % contour.len()];
                geometry.add_wide_line(
                    a.to_array(),
                    b.to_array(),
                    cut_plane.stroke_color,
                    PLANE_OUTLINE_WIDTH_PX,
                );
            }
        }
    }
}

impl_item3d_transform!(ScalarField3D);

/// The cut plane reads its data from the [`ScalarField3D`] it is a child of
/// (silx wires it with `copy=False`), so every operation that needs the volume
/// takes the parent.
impl CutPlane {
    /// Orient the plane along `normal` and move it to the volume centre (silx
    /// `PlaneOrientationItem`: `setNormal` then `moveToCenter`). The point is
    /// in the voxel frame, like [`CutPlane::set_point`].
    pub fn set_orientation(&mut self, field: &ScalarField3D, normal: Vec3) {
        self.set_normal(normal);
        if let Some((lo, hi)) = field.raw_bounds() {
            self.set_point((lo + hi) * 0.5);
        }
    }

    /// Clip the plane's point into the volume's bounding box (silx
    /// `CutPlane._keepPlaneInBBox`, run on data and transform changes). The box
    /// is the transformed data bounds, so the clip happens in scene space.
    pub fn keep_in_bbox(&mut self, field: &ScalarField3D) {
        let (Some((lo, hi)), Some(raw)) = (field.bounds(), field.raw_bounds()) else {
            return;
        };
        let matrix = field.transform.composed_matrix(Some(raw));
        let Some(inverse) = matrix.inverse() else {
            return;
        };
        let p = matrix.transform_point(self.plane.point(), false);
        let clipped = Vec3::new(
            p.x.clamp(lo.x, hi.x),
            p.y.clamp(lo.y, hi.y),
            p.z.clamp(lo.z, hi.z),
        );
        if clipped != p {
            self.set_point(inverse.transform_point(clipped, false));
        }
    }

    /// Set the colormap and resolve its autoscale bounds against `field` (silx
    /// `ScalarFieldView.setColormap` → `_syncSceneColormap`). Prefer this over
    /// [`set_colormap`](Self::set_colormap), which cannot see the volume and so
    /// leaves an autoscale colormap at its placeholder range.
    pub fn set_colormap_for(&mut self, field: &ScalarField3D, colormap: Colormap) {
        self.colormap = colormap;
        resolve_cut_plane_colormap(self, &field.volume.data);
    }

    /// Fit the colormap range to `field` (silx autoscales the
    /// cut-plane colormap over the volume data), returning the new `(vmin,
    /// vmax)`; the range is left unchanged when the field is empty.
    pub fn autoscale_colormap(&mut self, field: &ScalarField3D) -> (f64, f64) {
        if field.volume.data.is_empty() {
            return (self.colormap.vmin, self.colormap.vmax);
        }
        let values: Vec<f64> = field.volume.data.iter().map(|&v| f64::from(v)).collect();
        let (vmin, vmax) = self.colormap.autoscale_range(&values);
        self.colormap.set_vrange(vmin, vmax);
        (vmin, vmax)
    }

    /// Sample `field` at scene position `world` (inverse-mapped through the
    /// field's transform into the voxel frame) with this plane's interpolation,
    /// so a picked value matches the slice the user sees; `None` when the field
    /// is empty or the position lies outside the volume box.
    pub fn value_at(&self, field: &ScalarField3D, world: Vec3) -> Option<f32> {
        field.value_at_object(field.scene_to_object(world)?, self.interpolation)
    }

    /// Intersect the picking `segment` (`(near, far)` in scene space) with the
    /// plane, returning the scene position of the hit when it lies inside the
    /// volume box. Port of silx `items.volume.CutPlane._pickFull`: the pick ray
    /// is mapped into the field's frame, intersected, and the hit mapped back.
    pub fn pick(&self, field: &ScalarField3D, segment: (Vec3, Vec3)) -> Option<Vec3> {
        if field.volume.data.is_empty() {
            return None;
        }
        let a = field.scene_to_object(segment.0)?;
        let b = field.scene_to_object(segment.1)?;
        let hit = segment_plane_intersect(a, b, self.plane.normal(), self.plane.point())
            .into_iter()
            .find(|&hit| {
                field
                    .value_at_object(hit, ImageInterpolation::Nearest)
                    .is_some()
            })?;
        Some(if field.transform.is_identity() {
            hit
        } else {
            field
                .transform
                .composed_matrix(field.raw_bounds())
                .transform_point(hit, false)
        })
    }
}

impl SceneItem for CutPlane {
    fn is_data_item(&self) -> bool {
        false
    }
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    fn append_to_parent(&self, parent: &dyn SceneItem, geometry: &mut Scene3dGeometry) {
        let Some(field) = parent.as_any().downcast_ref::<ScalarField3D>() else {
            return;
        };
        let volume = &field.volume;
        append_cut_plane(
            geometry,
            &volume.data,
            volume.depth,
            volume.height,
            volume.width,
            self,
            field.raw_bounds(),
        );
    }
    fn parent_changed(&mut self, parent: &dyn SceneItem) {
        if let Some(field) = parent.as_any().downcast_ref::<ScalarField3D>() {
            resolve_cut_plane_colormap(self, &field.volume.data);
            self.keep_in_bbox(field);
        }
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        None
    }
    fn transform(&self) -> &Item3DTransform {
        &self.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.transform
    }
    fn type_name(&self) -> &'static str {
        "CutPlane"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Compute `(min, min_positive, max)` over the finite samples (silx
/// `ScalarField3D._computeRangeFromData` via `min_max(..., min_positive=True,
/// finite=True)`). `min_positive` is NaN when no sample is `> 0`; returns `None`
/// when there are no finite samples.
fn compute_data_range(data: &[f32]) -> Option<(f32, f32, f32)> {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut min_pos = f32::INFINITY;
    let mut any = false;
    for &v in data {
        if !v.is_finite() {
            continue;
        }
        any = true;
        min = min.min(v);
        max = max.max(v);
        if v > 0.0 {
            min_pos = min_pos.min(v);
        }
    }
    if !any {
        return None;
    }
    let min_pos = if min_pos.is_finite() {
        min_pos
    } else {
        f32::NAN
    };
    Some((min, min_pos, max))
}

/// One colormapped iso-surface of a [`ComplexField3D`]: the surface geometry is
/// extracted from the field's own [`ComplexMode`] (like a solid [`Isosurface`]),
/// but the surface is *coloured* by a second, independent mode's values through a
/// [`Colormap`].
///
/// Port of silx `plot3d.items.volume.ComplexIsosurface` with a colour mode ≠
/// `NONE` (`volume.py:711-801`): `_syncDataWithParent` takes the surface from
/// `parent.getData(mode=parent.getComplexMode())` and the colours from
/// `parent.getData(mode=self.getComplexMode())`, building a
/// `primitives.ColormapMesh3D` whose `alpha` is the iso colour's alpha channel.
/// The classic "iso-surface of amplitude coloured by phase". A solid
/// iso-surface (silx colour mode `NONE`) stays a plain [`Isosurface`] on the
/// field; this type is only the colormapped variant.
#[derive(Clone, Debug)]
pub struct ComplexIsosurface {
    /// Carries the iso level / auto-level; its colour's **alpha** channel is the
    /// surface alpha (silx `mesh.alpha = self._color[3]`), the RGB is unused.
    iso: Isosurface,
    /// The mode whose values colour the surface (silx `self.getComplexMode()`).
    color_mode: ComplexMode,
    /// The colormap applied to `color_mode`'s values.
    colormap: Colormap,
}

impl ComplexIsosurface {
    /// A fixed-level colormapped iso-surface. `color`'s alpha is the surface
    /// translucency (silx `mesh.alpha`); its RGB is ignored — the colormap
    /// supplies colour.
    pub fn new(level: f32, color_mode: ComplexMode, colormap: Colormap, color: Color32) -> Self {
        Self {
            iso: Isosurface::new(level, color),
            color_mode,
            colormap,
        }
    }

    /// An auto-level colormapped iso-surface: the level is recomputed by
    /// `auto(data)` against the field's own-mode projection on each data change
    /// (silx `setAutoLevelFunction`).
    pub fn new_auto(
        auto: fn(&[f32]) -> f32,
        color_mode: ComplexMode,
        colormap: Colormap,
        color: Color32,
    ) -> Self {
        Self {
            iso: Isosurface::new_auto(auto, color),
            color_mode,
            colormap,
        }
    }

    /// The resolved iso-level (NaN before an auto level is computed).
    pub fn level(&self) -> f32 {
        self.iso.level()
    }

    /// Set a fixed iso-level, clearing any auto-level function (silx `setLevel`).
    pub fn set_level(&mut self, level: f32) {
        self.iso.set_level(level);
    }

    /// True when the level is computed by an auto-level function.
    pub fn is_auto_level(&self) -> bool {
        self.iso.is_auto_level()
    }

    /// The auto-level function, if any (silx `getAutoLevelFunction`).
    pub fn auto_level_function(&self) -> Option<fn(&[f32]) -> f32> {
        self.iso.auto_level_function()
    }

    /// The colour mode used to colour the surface.
    pub fn color_mode(&self) -> ComplexMode {
        self.color_mode
    }

    /// Set the colour mode (silx `setComplexMode`).
    pub fn set_color_mode(&mut self, mode: ComplexMode) {
        self.color_mode = mode;
    }

    /// The surface alpha (silx `self._color[3]`).
    pub fn alpha(&self) -> u8 {
        self.iso.color().a()
    }

    /// Set the surface alpha (silx `setColor` alpha channel).
    pub fn set_alpha(&mut self, alpha: u8) {
        let c = self.iso.color();
        self.iso
            .set_color(Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha));
    }

    /// Read-only access to the colormap.
    pub fn colormap(&self) -> &Colormap {
        &self.colormap
    }

    /// Mutable access to the colormap.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        &mut self.colormap
    }

    /// Set the colormap (silx `ColormapMixIn.setColormap`).
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
    }

    /// Re-resolve against the parent field: the auto level against `geom_data`
    /// (the field's own-mode projection, which the surface is extracted from) and
    /// an autoscale colormap against `color_data` (the colour mode's projection,
    /// silx `_setColormappedData` → `_syncSceneColormap`). Fixed levels and
    /// pinned colormaps are left unchanged.
    fn resolve(&mut self, geom_data: &[f32], color_data: &[f32]) {
        self.iso.resolve(geom_data);
        let values: Vec<f64> = color_data.iter().map(|&v| f64::from(v)).collect();
        self.colormap = self.colormap.resolve(&values);
    }
}

impl SceneItem for ComplexIsosurface {
    fn is_data_item(&self) -> bool {
        false
    }
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    fn append_to_parent(&self, parent: &dyn SceneItem, geometry: &mut Scene3dGeometry) {
        let Some(field) = parent.as_any().downcast_ref::<ComplexField3D>() else {
            return;
        };
        let Some(color_data) = field.projected_data(self.color_mode) else {
            return;
        };
        append_colormapped_isosurface(
            geometry,
            &field.volume.data,
            &color_data,
            (field.depth, field.height, field.width),
            self,
        );
    }
    fn parent_changed(&mut self, parent: &dyn SceneItem) {
        if let Some(field) = parent.as_any().downcast_ref::<ComplexField3D>() {
            let color_data = field.projected_data(self.color_mode).unwrap_or_default();
            self.resolve(&field.volume.data, &color_data);
        }
    }
    fn draw_order(&self) -> f32 {
        -self.level()
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        None
    }
    fn transform(&self) -> &Item3DTransform {
        &self.iso.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.iso.transform
    }
    fn type_name(&self) -> &'static str {
        "ComplexIsosurface"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The sample of `data` (`zyx`, `width` contiguous) a pick at voxel-frame point
/// `p` reports: silx `CutPlane._pickFull` floors each coordinate (`int(point)`),
/// `Isosurface._pickFull` rounds half to even after the `0.5` marching-cubes
/// offset. `None` for a negative coordinate or one past the extent.
fn voxel_at(
    data: &[f32],
    (depth, height, width): (usize, usize, usize),
    p: Vec3,
    rounded: bool,
) -> Option<f32> {
    let index = |v: f32, n: usize| {
        let i = if rounded {
            (v - 0.5).round_ties_even()
        } else {
            v
        };
        (i >= 0.0 && (i as usize) < n).then_some(i as usize)
    };
    let (x, y, z) = (index(p.x, width)?, index(p.y, height)?, index(p.z, depth)?);
    data.get((z * height + y) * width + x).copied()
}

/// The cut plane of a [`ComplexField3D`] (silx `ComplexCutPlane`, a
/// `ComplexMixIn`): a [`CutPlane`] that may slice a different complex mode than
/// its field, e.g. PHASE through an ABSOLUTE iso-surface. Hidden by default.
#[derive(Clone, Debug, Default)]
pub struct ComplexCutPlane {
    cut: CutPlane,
    /// `None` follows the field's mode.
    mode: Option<ComplexMode>,
}

impl ComplexCutPlane {
    /// A cut plane following the field's mode.
    pub fn new() -> Self {
        Self::default()
    }

    /// The plane's geometry, colormap and interpolation.
    pub fn cut_plane(&self) -> &CutPlane {
        &self.cut
    }

    /// Mutable access to the plane.
    pub fn cut_plane_mut(&mut self) -> &mut CutPlane {
        &mut self.cut
    }

    /// The plane's own complex mode (silx `ComplexCutPlane.getComplexMode`):
    /// `None` follows the field's mode.
    pub fn complex_mode(&self) -> Option<ComplexMode> {
        self.mode
    }

    /// Give the plane its own complex mode (silx `setComplexMode`), or `None` to
    /// follow the field. Only [`ComplexField3D::SUPPORTED_MODES`] are accepted;
    /// an unsupported mode is ignored and `false` returned.
    pub fn set_complex_mode(&mut self, mode: Option<ComplexMode>) -> bool {
        if mode.is_some_and(|m| !ComplexField3D::SUPPORTED_MODES.contains(&m)) {
            return false;
        }
        self.mode = mode;
        true
    }

    /// The samples this plane slices: its own mode's projection, or the field's
    /// current one (silx `_syncDataWithParent`: `getData(mode)` and
    /// `getDataRange(mode)`).
    fn data_of<'a>(&self, field: &'a ComplexField3D) -> std::borrow::Cow<'a, [f32]> {
        match self.mode {
            Some(m) if m != field.mode => {
                std::borrow::Cow::Owned(field.projected_data(m).unwrap_or_default())
            }
            _ => std::borrow::Cow::Borrowed(&field.volume.data),
        }
    }
}

impl SceneItem for ComplexCutPlane {
    fn is_data_item(&self) -> bool {
        false
    }
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    fn append_to_parent(&self, parent: &dyn SceneItem, geometry: &mut Scene3dGeometry) {
        let Some(field) = parent.as_any().downcast_ref::<ComplexField3D>() else {
            return;
        };
        append_cut_plane(
            geometry,
            &self.data_of(field),
            field.depth,
            field.height,
            field.width,
            &self.cut,
            field.raw_bounds(),
        );
    }
    fn parent_changed(&mut self, parent: &dyn SceneItem) {
        if let Some(field) = parent.as_any().downcast_ref::<ComplexField3D>() {
            let data = self.data_of(field).into_owned();
            resolve_cut_plane_colormap(&mut self.cut, &data);
        }
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        None
    }
    fn transform(&self) -> &Item3DTransform {
        &self.cut.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.cut.transform
    }
    fn type_name(&self) -> &'static str {
        "ComplexCutPlane"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// A 3D complex field on a regular grid, visualised by projecting each sample to
/// a real scalar (the [`ComplexMode`]) and then reusing the [`ScalarField3D`]
/// machinery — marching-cubes iso-surfaces and the colormapped cut plane.
///
/// Port of silx `plot3d.items.volume.ComplexField3D` (+ `ComplexMixIn`). Holds
/// the `(depth, height, width)` complex field as parallel real/imaginary arrays
/// (`zyx`, `width` contiguous) and an inner `ScalarField3D` carrying the current
/// projection. Its cut plane ([`ComplexCutPlane`], hidden) and iso-surfaces are
/// child nodes: solid ones (silx colour mode NONE) are plain [`Isosurface`]s,
/// colormapped ones [`ComplexIsosurface`]s, which extract the surface from the
/// field mode but colour it by their own mode's values. Changing the mode goes
/// through `SceneTree::set_complex_mode`, which, as silx's `setComplexMode`,
/// removes every iso-surface (their levels were tied to the old mode's range)
/// and keeps the cut plane.
///
/// The mode is the shared silx `ComplexMode` ([`crate::core::complex`]); the six
/// scalar modes (`Absolute`, `Phase`, `Real`, `Imaginary`, `SquareAmplitude`,
/// `Log10Amplitude`) project to a real field. Documented simplification (matches
/// the rest of the port): silx's two hue-display modes (`AmplitudePhase`,
/// `Log10AmplitudePhase`) colour an iso-surface by phase rather than extract a
/// scalar; they are not ported and project to an all-zero field
/// ([`ComplexMode::to_scalar`] returns `0.0` for them).
#[derive(Clone, Debug)]
pub struct ComplexField3D {
    re: Vec<f32>,
    im: Vec<f32>,
    depth: usize,
    height: usize,
    width: usize,
    mode: ComplexMode,
    /// The current mode's projection.
    volume: Volume,
    transform: Item3DTransform,
}

impl Default for ComplexField3D {
    fn default() -> Self {
        Self::new()
    }
}

impl ComplexField3D {
    /// The modes silx plot3d `ComplexMixIn` supports (`_SUPPORTED_COMPLEX_MODES`);
    /// the two hue composites and log10 amplitude are 2D-only.
    pub const SUPPORTED_MODES: [ComplexMode; 5] = [
        ComplexMode::Real,
        ComplexMode::Imaginary,
        ComplexMode::Absolute,
        ComplexMode::Phase,
        ComplexMode::SquareAmplitude,
    ];

    /// An empty complex field with the default mode (amplitude, silx
    /// `ABSOLUTE`) and a hidden cut plane.
    pub fn new() -> Self {
        Self {
            re: Vec::new(),
            im: Vec::new(),
            mode: ComplexMode::Absolute,
            depth: 0,
            height: 0,
            width: 0,
            volume: Volume::default(),
            transform: Item3DTransform::default(),
        }
    }

    /// Set the complex field from parallel real/imaginary arrays, both row-major
    /// `(depth, height, width)` with `width` contiguous. Returns `false` (leaving
    /// the field unchanged) when the lengths disagree, `re.len() !=
    /// depth*height*width`, or any dimension is `< 2` (silx asserts
    /// `min(shape) >= 2`). The current mode's projection is pushed into the inner
    /// field (re-resolving auto-level iso-surfaces).
    pub fn set_data(
        &mut self,
        re: &[f32],
        im: &[f32],
        depth: usize,
        height: usize,
        width: usize,
    ) -> bool {
        if depth < 2 || height < 2 || width < 2 {
            return false;
        }
        let n = depth * height * width;
        if re.len() != n || im.len() != n {
            return false;
        }
        self.re = re.to_vec();
        self.im = im.to_vec();
        self.depth = depth;
        self.height = height;
        self.width = width;
        self.reproject();
        true
    }

    /// Builder form of [`set_data`](Self::set_data); inconsistent data leaves the
    /// field empty.
    pub fn with_data(
        mut self,
        re: &[f32],
        im: &[f32],
        depth: usize,
        height: usize,
        width: usize,
    ) -> Self {
        self.set_data(re, im, depth, height, width);
        self
    }

    /// The current complex visualisation mode.
    pub fn complex_mode(&self) -> ComplexMode {
        self.mode
    }

    /// Reproject the field to `mode` (silx `setComplexMode`); the tree entry
    /// point `SceneTree::set_complex_mode` also clears the iso-surface children.
    /// A no-op when the mode is unchanged.
    ///
    /// Only [`SUPPORTED_MODES`](Self::SUPPORTED_MODES) are accepted (silx asserts
    /// the mode is in `supportedComplexModes()`); returns `true` when the mode
    /// changed, `false` when it was unchanged or unsupported.
    pub(crate) fn set_complex_mode(&mut self, mode: ComplexMode) -> bool {
        if mode == self.mode || !Self::SUPPORTED_MODES.contains(&mode) {
            return false;
        }
        self.mode = mode;
        self.reproject();
        true
    }

    /// The projected real field of `mode` (silx `getData(mode=…)`), or `None`
    /// when no data is set.
    pub fn projected_data(&self, mode: ComplexMode) -> Option<Vec<f32>> {
        if self.re.is_empty() {
            return None;
        }
        Some(
            self.re
                .iter()
                .zip(&self.im)
                .map(|(&r, &i)| mode.to_scalar(r, i))
                .collect(),
        )
    }

    /// The `(min, min_positive, max)` range of `mode`'s projection over finite
    /// samples (silx `getDataRange(mode=…)`), or `None` when empty / all
    /// non-finite.
    pub fn data_range_for(&self, mode: ComplexMode) -> Option<(f32, f32, f32)> {
        let data = self.projected_data(mode)?;
        compute_data_range(&data)
    }

    /// The voxel value a pick on `plane` at scene position `world` reports: the
    /// plane's own mode's projection at the floored voxel (silx
    /// `CutPlane._pickFull` over `ComplexCutPlane` data).
    pub fn cut_plane_value_at(&self, plane: &ComplexCutPlane, world: Vec3) -> Option<f32> {
        let p = self.scene_to_object(world)?;
        voxel_at(&plane.data_of(self), self.dimensions(), p, false)
    }

    /// The voxel value an iso-surface pick at scene position `world` reports:
    /// the field's current projection at the rounded voxel (silx
    /// `ComplexIsosurface._syncDataWithParent` keeps the parent's mode data).
    pub fn isosurface_value_at(&self, world: Vec3) -> Option<f32> {
        let p = self.scene_to_object(world)?;
        voxel_at(&self.volume.data, self.dimensions(), p, true)
    }

    /// `p` in the object (voxel) frame, `None` when the transform is singular.
    fn scene_to_object(&self, p: Vec3) -> Option<Vec3> {
        if self.transform.is_identity() {
            return Some(p);
        }
        let inv = self
            .transform
            .composed_matrix(self.raw_bounds())
            .inverse()?;
        Some(inv.transform_point(p, false))
    }

    /// Field dimensions `(depth, height, width)`.
    pub fn dimensions(&self) -> (usize, usize, usize) {
        (self.depth, self.height, self.width)
    }

    /// True when no field data is set.
    pub fn is_empty(&self) -> bool {
        self.re.is_empty()
    }

    /// The current mode's projection of the field, `zyx` with `width`
    /// contiguous.
    pub fn data(&self) -> &[f32] {
        &self.volume.data
    }

    /// The volume bounding box through the item's transform, or `None` when no
    /// data is set.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.transform.transform_bounds(self.raw_bounds())
    }

    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.volume.raw_bounds()
    }

    /// The item's transform stack (silx `DataItem3D` transforms,
    /// `items/core.py:288-315`), delegated to the inner [`ScalarField3D`] so
    /// bounds, geometry, and the cut-plane pick follow it by construction.
    pub fn transform(&self) -> &Item3DTransform {
        &self.transform
    }

    /// Mutable access to the transform stack (silx setters,
    /// `items/core.py:335-485`).
    pub fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.transform
    }

    /// Store the current mode's projection; the children re-resolve against it
    /// on the next `SceneTree::sync_children` (silx `_syncDataWithParent`).
    fn reproject(&mut self) {
        let data: Vec<f32> = self
            .re
            .iter()
            .zip(&self.im)
            .map(|(&r, &i)| self.mode.to_scalar(r, i))
            .collect();
        self.volume.set(&data, self.depth, self.height, self.width);
    }
}

/// Pre-built [`Scene3dGeometry`] as a scene item: custom primitives (lines,
/// triangles, image layers…) with a transform stack. Its bounds are those of
/// the wrapped geometry.
#[derive(Clone, Debug, Default)]
pub struct GeometryItem {
    geometry: Scene3dGeometry,
    transform: Item3DTransform,
}

impl GeometryItem {
    /// Wrap `geometry`.
    pub fn new(geometry: Scene3dGeometry) -> Self {
        GeometryItem {
            geometry,
            transform: Item3DTransform::default(),
        }
    }

    /// Append the primitives through the item's transform.
    pub fn append_to(&self, geometry: &mut Scene3dGeometry) {
        append_with_transform(&self.transform, self.raw_bounds(), geometry, |g| {
            g.extend_from(&self.geometry)
        });
    }

    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.geometry.bounds()
    }
}

impl SceneItem for GeometryItem {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        GeometryItem::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        GeometryItem::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        &self.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.transform
    }
    fn type_name(&self) -> &'static str {
        "GeometryItem"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Scatter3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Scatter3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Scatter3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Scatter3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Scatter3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Scatter3D"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Scatter2D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Scatter2D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Scatter2D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Scatter2D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Scatter2D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Scatter2D"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Mesh3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Mesh3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Mesh3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Mesh3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Mesh3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Mesh3D"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for ColormapMesh3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        ColormapMesh3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        ColormapMesh3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        ColormapMesh3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        ColormapMesh3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "ColormapMesh"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Box3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Box3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Box3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Box3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Box3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Box"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Cylinder3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Cylinder3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Cylinder3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Cylinder3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Cylinder3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Cylinder"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for Hexagon3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        Hexagon3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        Hexagon3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        Hexagon3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        Hexagon3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "Hexagon"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for ImageData3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        ImageData3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        ImageData3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        ImageData3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        ImageData3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "ImageData"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for ImageRgba3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        ImageRgba3D::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        ImageRgba3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        ImageRgba3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        ImageRgba3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "ImageRgba"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for HeightMapData {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        HeightMapData::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        HeightMapData::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        HeightMapData::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        HeightMapData::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "HeightMapData"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for HeightMapRGBA {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        HeightMapRGBA::append_to(self, geometry);
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        HeightMapRGBA::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        HeightMapRGBA::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        HeightMapRGBA::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "HeightMapRGBA"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for ScalarField3D {
    fn append_to(&self, geometry: &mut Scene3dGeometry) {
        ScalarField3D::append_to(self, geometry);
    }
    /// silx `ScalarField3D.__init__` creates its cut plane, hidden.
    fn default_children(&self) -> Vec<(Box<dyn SceneItem>, bool)> {
        vec![(Box::new(CutPlane::new()), false)]
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        ScalarField3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        ScalarField3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        ScalarField3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "ScalarField3D"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl SceneItem for ComplexField3D {
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    /// silx `ComplexField3D.__init__` creates its cut plane, hidden.
    fn default_children(&self) -> Vec<(Box<dyn SceneItem>, bool)> {
        vec![(Box::new(ComplexCutPlane::new()), false)]
    }
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        ComplexField3D::raw_bounds(self)
    }
    fn transform(&self) -> &Item3DTransform {
        ComplexField3D::transform(self)
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        ComplexField3D::transform_mut(self)
    }
    fn type_name(&self) -> &'static str {
        "ComplexField3D"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    /// Column sums and sample vertices of silx `Box`/`Cylinder`/`Hexagon`
    /// meshes for two volumes rotated 30° about (1, 1, 0).
    #[test]
    fn cylindrical_volumes_match_silx_vertices_and_normals() {
        fn check(
            mesh: &Mesh3D,
            n: usize,
            psum: [f64; 3],
            nsum: [f64; 3],
            p5: [f32; 3],
            n5: [f32; 3],
        ) {
            let p = mesh.position_data();
            let nr = mesh.normal_data().expect("normals");
            assert_eq!(p.len(), n);
            let sum = |v: &[[f32; 3]]| {
                (0..3)
                    .map(|k| v.iter().map(|r| f64::from(r[k])).sum::<f64>())
                    .collect::<Vec<_>>()
            };
            for k in 0..3 {
                assert!((sum(p)[k] - psum[k]).abs() < 1e-3, "psum {k}");
                assert!((sum(nr)[k] - nsum[k]).abs() < 1e-3, "nsum {k}");
                assert!((p[5][k] - p5[k]).abs() < 1e-4, "p5 {k}");
                assert!((nr[5][k] - n5[k]).abs() < 1e-4, "n5 {k}");
            }
        }
        let pos = [[0.0, 0.0, 0.0], [2.0, 3.0, 4.0]];
        let red = [Color32::RED];
        let rot = (30.0, [1.0, 1.0, 0.0]);
        let mut b = Box3D::new();
        assert!(b.set_data([2.0, 1.0, 3.0], &red, &pos, rot));
        check(
            &b.mesh,
            96,
            [96.0, 144.0, 192.0],
            [-2.828_427, 2.828_427, -6.928_204],
            [1.429_849_1, -0.929_849_1, 0.768_708],
            [2.799_038_2, 0.200_961_86, -1.060_660_2],
        );
        let mut c = Cylinder3D::new();
        assert!(c.set_data(1.5, 2.0, &red, 7, &pos, rot));
        check(
            &c.mesh,
            168,
            [168.0, 252.0, 336.0],
            [-8.707_203, 8.707_205, -21.328_207],
            [1.753_072_5, -0.253_072_44, 0.335_695_33],
            [1.399_519_1, 0.100_480_95, -0.530_330_1],
        );
        let mut h = Hexagon3D::new();
        assert!(h.set_data(1.5, 2.0, &red, &pos, rot));
        check(
            &h.mesh,
            144,
            [144.0, 216.0, 288.0],
            [-8.267_027, 8.267_027, -20.25],
            [1.753_072_5, -0.253_072_44, 0.335_695_33],
            [2.524_519, 1.573_557_1, -0.388_228_53],
        );
    }

    /// silx `Scatter2D.setLineWidth` asserts `width >= 1`, so a smaller (or
    /// NaN) width raises and the previous width stays.
    #[test]
    fn scatter2d_line_width_below_one_is_rejected_not_clamped() {
        let mut s = Scatter2D::new();
        assert_eq!(s.line_width(), 1.0);
        s.set_line_width(2.5);
        for bad in [0.0, -1.0, 0.99, f32::NAN] {
            s.set_line_width(bad);
            assert_eq!(s.line_width(), 2.5, "{bad} replaced the width");
        }
        s.set_line_width(1.0);
        assert_eq!(s.line_width(), 1.0);
    }

    use super::*;
    use crate::render::scene3d_tree::{ItemId, SceneTree};

    /// silx `Geometry.__init__` asserts a non-empty vertex stream has at least
    /// 3 vertices, and a multiple of 3 for `triangles`.
    #[test]
    fn mesh_set_data_rejects_vertex_counts_the_draw_mode_cannot_form() {
        let p = |n: usize| vec![[0.0, 0.0, 0.0]; n];
        let white = || MeshColor::Uniform(Color32::WHITE);
        let cases = [
            (MeshDrawMode::Triangles, 4, None, false),
            (MeshDrawMode::Triangles, 6, None, true),
            (MeshDrawMode::Triangles, 2, None, false),
            (MeshDrawMode::TriangleStrip, 2, None, false),
            (MeshDrawMode::TriangleStrip, 4, None, true),
            (MeshDrawMode::Fan, 2, None, false),
            (MeshDrawMode::Fan, 3, None, true),
            (MeshDrawMode::Triangles, 0, None, true),
            // The stream is the index list when there is one.
            (MeshDrawMode::Triangles, 3, Some(vec![0, 1, 2, 0]), false),
            (
                MeshDrawMode::Triangles,
                3,
                Some(vec![0, 1, 2, 2, 1, 0]),
                true,
            ),
        ];
        for (mode, n, idx, ok) in cases {
            let mut m = Mesh3D::new();
            assert_eq!(
                m.set_data(&p(n), white(), None, mode, idx.as_deref()),
                ok,
                "Mesh3D {mode:?} n={n} idx={idx:?}"
            );
            let mut c = ColormapMesh3D::new();
            assert_eq!(
                c.set_data(&p(n), &vec![0.0; n], None, mode, idx.as_deref()),
                ok,
                "ColormapMesh3D {mode:?} n={n} idx={idx:?}"
            );
        }
    }

    #[test]
    fn data_getters_return_what_was_set() {
        let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let s3 = Scatter3D::new()
            .with_data(&[1.0, 2.0], &[3.0, 4.0], &[5.0, 6.0], &[7.0, 8.0])
            .with_marker(PointMarker::Plus)
            .with_size(9.0);
        assert_eq!(s3.x_data(), &[1.0, 2.0]);
        assert_eq!(s3.y_data(), &[3.0, 4.0]);
        assert_eq!(s3.z_data(), &[5.0, 6.0]);
        assert_eq!(s3.value_data(), &[7.0, 8.0]);
        assert_eq!((s3.marker(), s3.size()), (PointMarker::Plus, 9.0));

        let s2 = Scatter2D::new().with_data(&[1.0, 2.0], &[3.0, 4.0], &[5.0, 6.0]);
        assert_eq!(
            (s2.x_data(), s2.y_data(), s2.value_data()),
            (&[1.0, 2.0][..], &[3.0, 4.0][..], &[5.0, 6.0][..])
        );

        let mesh = Mesh3D::new().with_data(
            &pos,
            MeshColor::Uniform(Color32::RED),
            None,
            MeshDrawMode::Triangles,
            Some(&[0, 1, 2]),
        );
        assert_eq!(mesh.position_data(), &pos);
        assert!(matches!(mesh.color_data(), MeshColor::Uniform(c) if *c == Color32::RED));
        assert_eq!(
            (mesh.normal_data(), mesh.indices()),
            (None, Some(&[0u32, 1, 2][..]))
        );

        let cm =
            ColormapMesh3D::new().with_data(&pos, &[1.0, 2.0, 3.0], None, MeshDrawMode::Fan, None);
        assert_eq!(cm.position_data(), &pos);
        assert_eq!(cm.value_data(), &[1.0, 2.0, 3.0]);
        assert!(cm.indices().is_none());

        let img = ImageData3D::new().with_data(&[1.0, 2.0, 3.0, 4.0], 2, 2);
        assert_eq!(img.data(), &[1.0, 2.0, 3.0, 4.0]);
        assert_eq!((img.origin(), img.scale()), ([0.0; 3], [1.0; 2]));

        let hm = HeightMapData::new().with_data(&[1.0, 2.0, 3.0, 4.0], 2, 2);
        assert_eq!(hm.height_data(), &[1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn scatter_sizes_array_and_scale_factor_set_each_drawn_marker_size() {
        let (x, y, z, v) = ([0.0, 1.0, 2.0], [0.0; 3], [0.0; 3], [0.0, 1.0, 2.0]);
        let mut s3 = Scatter3D::new().with_data(&x, &y, &z, &v);
        let (x2, y2) = ([0.0f64, 1.0, 2.0], [0.0f64; 3]);
        let mut s2 = Scatter2D::new().with_data(&x2, &y2, &v);
        s3.set_sizes(&[2.0, 4.0, 8.0]);
        s2.set_sizes(&[2.0, 4.0, 8.0]);
        s3.set_size_scale_factor(2.0);
        s2.set_size_scale_factor(2.0);
        let sizes = |f: &dyn Fn(&mut Scene3dGeometry)| {
            let mut g = Scene3dGeometry::new();
            f(&mut g);
            g.points.iter().map(|p| p.size).collect::<Vec<_>>()
        };
        assert_eq!(sizes(&|g| s3.append_to(g)), vec![4.0, 8.0, 16.0]);
        assert_eq!(sizes(&|g| s2.append_to(g)), vec![4.0, 8.0, 16.0]);
        assert_eq!(s3.sizes(), Some(&[2.0, 4.0, 8.0][..]));
        // A single size replaces the array; '.' keeps silx's ceil(size/2)+1.
        s3.set_size(6.0);
        s3.set_marker(PointMarker::Point);
        assert!(s3.sizes().is_none());
        assert_eq!(sizes(&|g| s3.append_to(g)), vec![8.0; 3]);
    }

    /// The 2 px plane outline's endpoints, flattened (it lives in `wide_lines`).
    fn outline(g: &Scene3dGeometry) -> Vec<crate::render::gpu_scene3d::Scene3dVertex> {
        g.wide_lines.iter().flat_map(|w| [w.a, w.b]).collect()
    }

    /// A 3×3×3 ramp field whose value equals its `z` index (so a known world
    /// position has a predictable sample): `data[z][y][x] = z`.
    /// A scalar field in a scene tree with its cut-plane child node, as the
    /// widgets use it.
    struct Rig {
        tree: SceneTree,
        field: ItemId,
        cut: ItemId,
    }

    impl Rig {
        fn new(field: ScalarField3D) -> Self {
            let mut tree = SceneTree::new();
            let field = tree.add_to_root(field);
            let cut = tree.children(field)[0];
            Rig { tree, field, cut }
        }
        fn field(&self) -> &ScalarField3D {
            self.tree.item(self.field).unwrap()
        }
        fn field_mut(&mut self) -> &mut ScalarField3D {
            self.tree.item_mut(self.field).unwrap()
        }
        fn cut(&mut self) -> &CutPlane {
            self.tree.sync_children();
            self.tree.item(self.cut).unwrap()
        }
        fn cut_mut(&mut self) -> &mut CutPlane {
            self.tree.sync_children();
            self.tree.item_mut(self.cut).unwrap()
        }
        fn with_cut<R>(&mut self, f: impl FnOnce(&mut CutPlane, &ScalarField3D) -> R) -> R {
            let (cut, field) = self
                .tree
                .child_with_parent_mut::<CutPlane, ScalarField3D>(self.cut)
                .unwrap();
            f(cut, field)
        }
        fn show(&mut self, visible: bool) {
            self.tree.set_visible(self.cut, visible);
        }
        fn add_iso(&mut self, iso: Isosurface) -> ItemId {
            self.tree.add(self.field, iso).unwrap()
        }
        fn isos(&mut self) -> Vec<(ItemId, &Isosurface)> {
            self.tree.sync_children();
            self.tree
                .children(self.field)
                .into_iter()
                .filter_map(|id| Some((id, self.tree.item::<Isosurface>(id)?)))
                .collect()
        }
        fn geometry(&mut self) -> Scene3dGeometry {
            self.tree.sync_children();
            self.tree.geometry()
        }
    }

    fn ramp_field() -> ScalarField3D {
        let (d, h, w) = (3usize, 3usize, 3usize);
        let mut data = vec![0.0f32; d * h * w];
        for z in 0..d {
            for y in 0..h {
                for x in 0..w {
                    data[(z * h + y) * w + x] = z as f32;
                }
            }
        }
        ScalarField3D::new().with_data(&data, d, h, w)
    }

    #[test]
    fn colormapped_items_default_to_gray_autoscale_like_silx() {
        // silx ColormapMixIn items default to gray + autoscale
        // (vmin=vmax=None): the range must track the data, not a fixed [0, 1].
        assert!(Scatter3D::new().colormap().is_autoscale());
        assert!(Scatter2D::new().colormap().is_autoscale());
        assert!(ColormapMesh3D::new().colormap().is_autoscale());
        assert!(ImageData3D::new().colormap().is_autoscale());
        assert!(HeightMapData::new().colormap().is_autoscale());
        assert!(CutPlane::new().colormap().is_autoscale());
        // silx `InterpolationMixIn` starts the item at 'nearest' (mixins.py:64).
        assert_eq!(CutPlane::new().interpolation(), ImageInterpolation::Nearest);
        // Gray palette (silx `ColormapMixIn` default colormap name).
        assert_eq!(
            Scatter3D::new().colormap().lut,
            Colormap::new(ColormapName::Gray, 0.0, 1.0).lut
        );
    }

    #[test]
    fn set_data_resolves_the_default_colormap_to_the_data_range() {
        // A default (autoscale) colormap fed out-of-[0,1] data resolves its
        // range to the data min/max — silx `_syncSceneColormap` on data change.
        let mut s = Scatter3D::new();
        s.set_data(&[0.0, 1.0, 2.0], &[0.0; 3], &[0.0; 3], &[10.0, 30.0, 20.0]);
        assert_eq!((s.colormap().vmin, s.colormap().vmax), (10.0, 30.0));

        let mut img = ImageData3D::new();
        img.set_data(&[-5.0, 0.0, 5.0, 15.0], 2, 2);
        assert_eq!((img.colormap().vmin, img.colormap().vmax), (-5.0, 15.0));
    }

    #[test]
    fn scatter3d_single_values_are_broadcast_to_every_point() {
        let mut s = Scatter3D::new();
        assert!(s.set_data(&[0.0, 1.0, 2.0], &[5.0], &[6.0], &[7.0]));
        assert_eq!(s.y_data(), &[5.0, 5.0, 5.0]);
        assert_eq!(s.z_data(), &[6.0, 6.0, 6.0]);
        assert_eq!(s.value_data(), &[7.0, 7.0, 7.0]);
        // Any other length is still rejected and leaves the data.
        assert!(!s.set_data(&[0.0, 1.0, 2.0], &[1.0, 2.0], &[6.0], &[7.0]));
        assert_eq!(s.x_data().len(), 3);
    }

    #[test]
    fn set_data_leaves_a_pinned_colormap_untouched() {
        // A user-pinned colormap must NOT be re-ranged by data (silx keeps a
        // set vmin/vmax across data updates).
        let mut s = Scatter3D::new();
        s.set_colormap(Colormap::new(ColormapName::Viridis, 0.0, 1.0));
        s.set_data(&[0.0, 1.0], &[0.0; 2], &[0.0; 2], &[100.0, 200.0]);
        assert_eq!((s.colormap().vmin, s.colormap().vmax), (0.0, 1.0));
    }

    #[test]
    fn cut_plane_autoscales_to_the_volume_on_set_data() {
        // The cut-plane colormap defaults to autoscale and, per silx
        // ScalarFieldView, re-ranges to the volume when data is set. The ramp
        // field spans z = 0..2, so MINMAX → (0, 2).
        let mut rig = Rig::new(ramp_field());
        let cm = rig.cut().colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 2.0));
    }

    #[test]
    fn cut_plane_child_re_ranges_when_the_parent_data_changes() {
        // silx re-autoscales the cut plane on the parent's `sigItemChanged`.
        let mut rig = Rig::new(ramp_field());
        assert_eq!(rig.cut().colormap().vmax, 2.0);
        let data: Vec<f32> = (0..27).map(|i| i as f32).collect();
        rig.field_mut().set_data(&data, 3, 3, 3);
        let cm = rig.cut().colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 26.0));
    }

    #[test]
    fn set_cut_plane_colormap_resolves_against_the_volume() {
        // Swapping to another autoscale colormap re-ranges against the field
        // (not the placeholder [0, 1]).
        let mut rig = Rig::new(ramp_field());
        rig.with_cut(|cut, field| {
            cut.set_colormap_for(field, Colormap::autoscale(ColormapName::Viridis))
        });
        let cm = rig.cut().colormap();
        assert_eq!(cm.lut, Colormap::new(ColormapName::Viridis, 0.0, 1.0).lut);
        assert_eq!((cm.vmin, cm.vmax), (0.0, 2.0));
    }

    #[test]
    fn value_at_samples_inside_and_rejects_outside_the_box() {
        let mut rig = Rig::new(ramp_field());
        rig.cut_mut().set_interpolation(ImageInterpolation::Linear);
        let at = |rig: &mut Rig, p: Vec3| rig.with_cut(|cut, field| cut.value_at(field, p));
        // Voxel-centre convention: world (·,·,1.5) is exactly z-index 1 → value 1.0.
        let v = at(&mut rig, Vec3::new(1.5, 1.5, 1.5)).expect("inside the box");
        assert!((v - 1.0).abs() < 1e-5, "sampled {v}");
        // World z = 2.0 is half-way between z-index 1 (=1) and 2 (=2) → 1.5.
        let mid = at(&mut rig, Vec3::new(1.5, 1.5, 2.0)).expect("inside");
        assert!((mid - 1.5).abs() < 1e-5, "sampled {mid}");
        // The voxel centre at z-index 2 reads exactly 2.0.
        let top = at(&mut rig, Vec3::new(1.5, 1.5, 2.5)).expect("inside");
        assert!((top - 2.0).abs() < 1e-5, "sampled {top}");
        // Outside the (0,0,0)..(3,3,3) box → None (no edge-clamp leak).
        assert!(at(&mut rig, Vec3::new(3.5, 1.0, 1.0)).is_none());
        assert!(at(&mut rig, Vec3::new(-0.1, 1.0, 1.0)).is_none());
        // Empty field → None.
        let mut empty = Rig::new(ScalarField3D::new());
        assert!(at(&mut empty, Vec3::new(1.0, 1.0, 1.0)).is_none());
    }

    #[test]
    fn selected_region_is_clipped_defaulted_and_kept_through_set_data() {
        let mut f = ramp_field();
        assert!(f.selected_region().is_none());
        // 3x3x3 ramp: z beyond the shape is clipped, reversed y is ordered,
        // None x takes the whole axis.
        assert!(f.set_selected_region(Some((-2, 9)), Some((2, 1)), None));
        let r = f.selected_region().expect("region");
        assert_eq!(r.array_range, [[0, 3], [1, 2], [0, 3]]);
        assert_eq!(r.data_range, [[0.0, 3.0], [1.0, 2.0], [0.0, 3.0]]);
        assert!(!f.set_selected_region(Some((0, 3)), Some((1, 2)), None));
        // Shrinking the data clips the kept selection (silx setData).
        assert!(f.set_data(&[0.0; 8], 2, 2, 2));
        assert_eq!(
            f.selected_region().unwrap().array_range,
            [[0, 2], [1, 2], [0, 2]]
        );
        assert!(f.set_selected_region(None, None, None));
        assert!(f.selected_region().is_none());
    }

    #[test]
    fn selected_region_draws_a_twelve_edge_box() {
        let mut f = ramp_field();
        let mut g = Scene3dGeometry::new();
        f.append_to(&mut g);
        let before = g.lines.len();
        f.set_selected_region(Some((1, 2)), Some((1, 2)), Some((1, 2)));
        let mut g = Scene3dGeometry::new();
        f.append_to(&mut g);
        assert_eq!(g.lines.len() - before, 12 * 2);
    }

    #[test]
    fn set_cut_plane_orientation_sets_the_normal_and_centres_the_plane() {
        // silx `PlaneOrientationItem.__editorChanged`: setNormal + moveToCenter.
        let mut rig = Rig::new(ramp_field());
        rig.with_cut(|cut, field| cut.set_orientation(field, Vec3::new(1.0, 0.0, 0.0)));
        let plane = rig.cut().plane();
        assert_eq!(plane.normal(), Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(plane.point(), Vec3::new(1.5, 1.5, 1.5));
    }

    #[test]
    fn cut_plane_value_at_is_the_floor_index_voxel_regardless_of_interpolation() {
        let mut rig = Rig::new(ramp_field());
        rig.cut_mut().set_interpolation(ImageInterpolation::Linear);
        let field = rig.field();
        // z = 2.0 interpolates to 1.5, but silx reads the voxel int(2.0) = 2.
        assert_eq!(
            field.cut_plane_value_at(Vec3::new(1.5, 1.5, 2.0)),
            Some(2.0)
        );
        assert_eq!(
            field.cut_plane_value_at(Vec3::new(1.5, 1.5, 1.99)),
            Some(1.0)
        );
        // silx rejects a negative coordinate and an index past the extent.
        assert!(
            field
                .cut_plane_value_at(Vec3::new(-0.1, 1.0, 1.0))
                .is_none()
        );
        assert!(field.cut_plane_value_at(Vec3::new(3.0, 1.0, 1.0)).is_none());
    }

    #[test]
    fn cut_plane_slices_match_silx_scalar_field_view() {
        // silx ScalarFieldView.CutPlane.getImageData on
        // d[z,y,x] = (3z + 5y + 7x) % 11, shape (4,5,6), nearest.
        let (d, h, w) = (4usize, 5usize, 6usize);
        let data: Vec<f32> = (0..d * h * w)
            .map(|i| {
                let (z, y, x) = (i / (h * w), (i / w) % h, i % w);
                ((3 * z + 5 * y + 7 * x) % 11) as f32
            })
            .collect();
        let mut field = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        field
            .cut_mut()
            .set_interpolation(ImageInterpolation::Nearest);
        let at =
            |rig: &mut Rig, p: Vec3| rig.with_cut(|cut, field| cut.value_at(field, p)).unwrap();
        // Plane y = 2 (silx image [x][z]); plane y = 2.5 gives the same slice.
        for py in [2.0, 2.5] {
            field.cut_mut().set_point(Vec3::new(0.0, py, 0.0));
            assert_eq!(at(&mut field, Vec3::new(0.5, py, 0.5)), 10.0); // [0][0]
            assert_eq!(at(&mut field, Vec3::new(1.5, py, 2.5)), 1.0); // [1][2]
            assert_eq!(at(&mut field, Vec3::new(5.5, py, 3.5)), 10.0); // [5][3]
        }
        // Plane x = 3 (silx image [z][y]): [0][0]=10, [1][2]=1, [3][4]=6.
        assert_eq!(at(&mut field, Vec3::new(3.0, 0.5, 0.5)), 10.0);
        assert_eq!(at(&mut field, Vec3::new(3.0, 2.5, 1.5)), 1.0);
        assert_eq!(at(&mut field, Vec3::new(3.0, 4.5, 3.5)), 6.0);
        // Plane z = 1 (silx image [y][x]): [0][0]=3, [1][1]=4, [4][5]=3.
        assert_eq!(at(&mut field, Vec3::new(0.5, 0.5, 1.0)), 3.0);
        assert_eq!(at(&mut field, Vec3::new(1.5, 1.5, 1.0)), 4.0);
        assert_eq!(at(&mut field, Vec3::new(5.5, 4.5, 1.0)), 3.0);
    }

    #[test]
    fn pick_cut_plane_hidden_is_none_visible_hits_inside_box() {
        let mut rig = Rig::new(ramp_field());
        // Default cut plane: normal (0,1,0) through the origin — through y = 0.
        // Move it to y = 1.5 (mid-volume) so a ray along -Y crosses it inside the box.
        rig.cut_mut().set_point(Vec3::new(0.0, 1.5, 0.0));

        // A segment piercing the plane at world (1.5, 1.5, 1.5).
        let seg = (Vec3::new(1.5, 3.0, 1.5), Vec3::new(1.5, 0.0, 1.5));

        // The plane is hidden by default and a hidden node is not picked.
        assert!(!rig.tree.is_drawn(rig.cut));
        rig.show(true);
        assert!(rig.tree.is_drawn(rig.cut));
        let hit = rig
            .with_cut(|cut, field| cut.pick(field, seg))
            .expect("visible plane is crossed inside the box");
        assert!((hit.y - 1.5).abs() < 1e-5, "hit on the plane: {hit:?}");
        // The sampled value there matches value_at: world z = 1.5 is z-index 1 → 1.0.
        let value = rig
            .with_cut(|cut, field| cut.value_at(field, hit))
            .expect("hit is inside the box");
        assert!((value - 1.0).abs() < 1e-5, "value {value}");
    }

    #[test]
    fn pick_cut_plane_outside_box_is_none() {
        let mut rig = Rig::new(ramp_field());
        rig.show(true);
        // Plane at y = 1.5, but the ray crosses it far outside the x/z box extent.
        rig.cut_mut().set_point(Vec3::new(0.0, 1.5, 0.0));
        let seg = (Vec3::new(9.0, 3.0, 9.0), Vec3::new(9.0, 0.0, 9.0));
        assert!(rig.with_cut(|cut, field| cut.pick(field, seg)).is_none());
    }

    #[test]
    fn field_transform_moves_bounds_value_and_cut_plane_pick_together() {
        // A translated field (silx DataItem3D setTranslation): bounds, the
        // scene-frame value sampler, and the cut-plane pick must all read the
        // same composed transform — one owner, no per-path drift.
        let mut rig = Rig::new(ramp_field());
        rig.field_mut()
            .transform_mut()
            .set_translation(10.0, 0.0, 0.0);
        let field = rig.field();

        // Bounds follow the transform.
        let (lo, hi) = field.bounds().expect("has data");
        assert_eq!(lo, Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(hi, Vec3::new(13.0, 3.0, 3.0));

        // value_at takes scene coordinates: the voxel-frame sample (1.5,1.5,1.5)
        // (= value 1.0) now lives at x + 10; the raw location reads None.
        let at = |rig: &mut Rig, p: Vec3| rig.with_cut(|cut, field| cut.value_at(field, p));
        let v = at(&mut rig, Vec3::new(11.5, 1.5, 1.5)).expect("inside the translated box");
        assert!((v - 1.0).abs() < 1e-5, "sampled {v}");
        assert!(at(&mut rig, Vec3::new(1.5, 1.5, 1.5)).is_none());

        // Cut plane at voxel-frame y = 1.5: a scene-frame segment over the
        // translated box hits it, and the hit comes back in scene coordinates.
        rig.show(true);
        rig.cut_mut().set_point(Vec3::new(0.0, 1.5, 0.0));
        let seg = (Vec3::new(11.5, 3.0, 1.5), Vec3::new(11.5, 0.0, 1.5));
        let hit = rig
            .with_cut(|cut, field| cut.pick(field, seg))
            .expect("crosses inside the box");
        assert!(
            (hit.x - 11.5).abs() < 1e-4 && (hit.y - 1.5).abs() < 1e-4,
            "scene-frame hit: {hit:?}"
        );
        // Feeding the returned scene position back into value_at agrees.
        let value = at(&mut rig, hit).expect("hit inside the box");
        assert!((value - 1.0).abs() < 1e-5, "value {value}");

        // The same segment placed over the RAW (untransformed) box misses.
        let raw_seg = (Vec3::new(1.5, 3.0, 1.5), Vec3::new(1.5, 0.0, 1.5));
        assert!(
            rig.with_cut(|cut, field| cut.pick(field, raw_seg))
                .is_none()
        );
    }

    #[test]
    fn set_data_rejects_length_mismatch() {
        let mut s = Scatter3D::new();
        assert!(!s.set_data(&[0.0, 1.0], &[0.0, 1.0, 2.0], &[0.0, 1.0], &[0.0, 1.0]));
        assert!(s.is_empty(), "rejected data must not be partially stored");
        assert!(s.set_data(&[0.0, 1.0], &[2.0, 3.0], &[4.0, 5.0], &[6.0, 7.0]));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn append_to_colours_each_point_through_the_colormap() {
        // A ramp colormap over [0, 4]: value 0 → LUT index 0, value 4 → index 255.
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 4.0);
        let s = Scatter3D::new()
            .with_colormap(cmap.clone())
            .with_marker(PointMarker::Square)
            .with_size(8.0)
            .with_data(
                &[0.0, 1.0, 2.0],
                &[0.0, 0.0, 0.0],
                &[0.0, 0.0, 0.0],
                &[0.0, 2.0, 4.0],
            );

        let mut g = Scene3dGeometry::new();
        s.append_to(&mut g);

        // One point per datum, each at its position, all square, all size 8.
        assert_eq!(g.points.len(), 3);
        assert_eq!(g.points[1].pos, [1.0, 0.0, 0.0]);
        for p in &g.points {
            assert_eq!(p.size, 8.0);
            assert_eq!(p.marker, PointMarker::Square.id());
        }

        // Colors match the colormap LUT lookup (premultiplied at upload).
        let expect = |v: f64| {
            let [r, gg, b, a] = cmap.color_at(v);
            egui::Rgba::from(Color32::from_rgba_unmultiplied(r, gg, b, a)).to_array()
        };
        assert_eq!(g.points[0].color, expect(0.0));
        assert_eq!(g.points[2].color, expect(4.0));
        // The endpoints differ (the value actually drives the color).
        assert_ne!(g.points[0].color, g.points[2].color);
    }

    #[test]
    fn autoscale_colormap_fits_value_range() {
        let mut s =
            Scatter3D::new().with_data(&[0.0, 1.0, 2.0], &[0.0; 3], &[0.0; 3], &[-5.0, 0.0, 10.0]);
        let (vmin, vmax) = s.autoscale_colormap();
        assert_eq!((vmin, vmax), (-5.0, 10.0));
        assert_eq!(s.colormap().vmin, -5.0);
        assert_eq!(s.colormap().vmax, 10.0);
    }

    #[test]
    fn explicit_colormap_fit_survives_new_data() {
        // silx `scaleColormapRangeToStack`: an explicit fit pins the range
        // (`setVRange`), so the next data update must not re-autoscale it.
        let mut s =
            Scatter3D::new().with_data(&[0.0, 1.0, 2.0], &[0.0; 3], &[0.0; 3], &[-5.0, 0.0, 10.0]);
        let fitted = s.autoscale_colormap();
        s.set_data(&[0.0, 1.0], &[0.0; 2], &[0.0; 2], &[100.0, 200.0]);
        assert_eq!((s.colormap().vmin, s.colormap().vmax), fitted);

        let mut rig = Rig::new(ramp_field());
        let fitted = rig.with_cut(|cut, field| cut.autoscale_colormap(field));
        let pinned = rig.cut().colormap().clone();
        rig.with_cut(|cut, field| cut.set_colormap_for(field, pinned));
        let cm = rig.cut().colormap();
        assert_eq!((cm.vmin, cm.vmax), fitted);
        assert!(!cm.is_autoscale());
    }

    #[test]
    fn bounds_brackets_the_points() {
        assert!(Scatter3D::new().bounds().is_none());
        let s = Scatter3D::new().with_data(
            &[-1.0, 2.0, 0.5],
            &[3.0, -2.0, 1.0],
            &[0.0, 4.0, -1.0],
            &[0.0; 3],
        );
        let (min, max) = s.bounds().expect("non-empty bounds");
        assert_eq!((min.x, min.y, min.z), (-1.0, -2.0, -1.0));
        assert_eq!((max.x, max.y, max.z), (2.0, 3.0, 4.0));
    }

    #[test]
    fn scatter2d_set_data_rejects_length_mismatch() {
        let mut s = Scatter2D::new();
        assert!(!s.set_data(&[0.0, 1.0], &[0.0], &[0.0, 1.0]));
        assert!(s.is_empty(), "rejected data must not be partially stored");
        assert!(s.set_data(&[0.0, 1.0], &[2.0, 3.0], &[4.0, 5.0]));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn scatter2d_single_value_is_broadcast_to_every_point() {
        // silx `Scatter2D.setData`: a single scalar value is accepted.
        let mut s = Scatter2D::new();
        assert!(s.set_data(&[0.0, 1.0, 2.0], &[0.0, 1.0, 2.0], &[7.0]));
        assert_eq!(s.len(), 3);
        assert_eq!(s.value_data(), &[7.0, 7.0, 7.0]);
        // A longer, wrong-length value array is still rejected.
        assert!(!s.set_data(&[0.0, 1.0, 2.0], &[0.0, 1.0, 2.0], &[1.0, 2.0]));
    }

    #[test]
    fn scatter2d_points_mode_lies_on_z0_plane_or_lifts_to_value() {
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 4.0);
        // Flat (default): z = 0 for every point.
        let flat = Scatter2D::new()
            .with_colormap(cmap.clone())
            .with_marker(PointMarker::Square)
            .with_size(8.0)
            .with_data(&[0.0, 1.0, 2.0], &[0.0, 0.0, 0.0], &[0.0, 2.0, 4.0]);
        let mut g = Scene3dGeometry::new();
        flat.append_to(&mut g);
        assert_eq!(g.points.len(), 3);
        for p in &g.points {
            assert_eq!(p.pos[2], 0.0, "flat scatter sits on z=0");
            assert_eq!(p.size, 8.0);
            assert_eq!(p.marker, PointMarker::Square.id());
        }
        // Colour is driven by value (same CPU colormap lookup as Scatter3D).
        let expect = |v: f64| {
            let [r, gg, b, a] = cmap.color_at(v);
            egui::Rgba::from(Color32::from_rgba_unmultiplied(r, gg, b, a)).to_array()
        };
        assert_eq!(g.points[0].color, expect(0.0));
        assert_eq!(g.points[2].color, expect(4.0));
        assert_ne!(g.points[0].color, g.points[2].color);

        // Height-map mode: z = value.
        let hm = Scatter2D::new()
            .with_data(&[0.0, 1.0, 2.0], &[0.0, 0.0, 0.0], &[0.0, 2.0, 4.0])
            .with_height_map(true);
        let mut g2 = Scene3dGeometry::new();
        hm.append_to(&mut g2);
        assert_eq!(g2.points[0].pos[2], 0.0);
        assert_eq!(g2.points[1].pos[2], 2.0);
        assert_eq!(g2.points[2].pos[2], 4.0);
    }

    #[test]
    fn scatter2d_lines_wider_than_one_pixel_use_the_wide_line_channel() {
        let s = Scatter2D::new()
            .with_data(
                &[0.0, 1.0, 0.0, 1.0],
                &[0.0, 0.0, 1.0, 1.0],
                &[0.0, 1.0, 2.0, 3.0],
            )
            .with_visualization(Scatter2DVisualization::Lines)
            .with_line_width(3.0);
        let mut g = Scene3dGeometry::new();
        s.append_to(&mut g);
        assert!(g.lines.is_empty());
        assert_eq!(g.wide_lines.len(), 5);
        assert!(g.wide_lines.iter().all(|w| w.width == 3.0));
    }

    #[test]
    fn scatter2d_lines_mode_emits_unique_triangulation_edges() {
        // Unit square → 2 Delaunay triangles sharing a diagonal → 5 unique edges.
        let s = Scatter2D::new()
            .with_data(
                &[0.0, 1.0, 0.0, 1.0],
                &[0.0, 0.0, 1.0, 1.0],
                &[0.0, 1.0, 2.0, 3.0],
            )
            .with_visualization(Scatter2DVisualization::Lines);
        let mut g = Scene3dGeometry::new();
        s.append_to(&mut g);
        // 5 segments, two vertices each; all flat on z = 0.
        assert_eq!(g.lines.len(), 10);
        for v in &g.lines {
            assert_eq!(v.pos[2], 0.0);
        }
        // The first edge is (index 0, index 1); its endpoints carry their own
        // colormap colour, so the segment gradients (values 0 vs 1 differ).
        assert_ne!(g.lines[0].color, g.lines[1].color);
        // Nothing emitted to the point / mesh channels.
        assert!(g.points.is_empty());
        assert!(g.meshes.is_empty());
    }

    #[test]
    fn scatter2d_solid_mode_fills_triangles_coloured_by_value() {
        let s = Scatter2D::new()
            .with_data(
                &[0.0, 1.0, 0.0, 1.0],
                &[0.0, 0.0, 1.0, 1.0],
                &[0.0, 1.0, 2.0, 3.0],
            )
            .with_visualization(Scatter2DVisualization::Solid);
        let mut g = Scene3dGeometry::new();
        s.append_to(&mut g);
        // 2 triangles × 3 vertices.
        assert_eq!(g.meshes.len(), 6);
        for v in &g.meshes {
            assert_eq!(v.pos[2], 0.0, "flat solid sits on z=0");
            // Flat z=0 triangles → the ±Z plane normal (winding-agnostic check).
            assert!(
                (v.normal[2].abs() - 1.0).abs() < 1e-5,
                "expected plane normal, got {:?}",
                v.normal
            );
        }
        assert!(g.points.is_empty());
        assert!(g.lines.is_empty());
    }

    #[test]
    fn scatter2d_degenerate_input_draws_nothing_in_triangulated_modes() {
        // Collinear points → empty Delaunay → no edges / triangles (silx skips the
        // renderer when the tesselation fails).
        let collinear =
            Scatter2D::new().with_data(&[0.0, 1.0, 2.0], &[0.0, 1.0, 2.0], &[0.0, 1.0, 2.0]);
        let mut g = Scene3dGeometry::new();
        collinear
            .clone()
            .with_visualization(Scatter2DVisualization::Lines)
            .append_to(&mut g);
        assert!(g.lines.is_empty());
        let mut g2 = Scene3dGeometry::new();
        collinear
            .with_visualization(Scatter2DVisualization::Solid)
            .append_to(&mut g2);
        assert!(g2.meshes.is_empty());
    }

    #[test]
    fn scatter2d_bounds_flat_collapses_z_height_map_spans_value() {
        assert!(Scatter2D::new().bounds().is_none());
        // Flat: the z bracket collapses to [0, 0].
        let flat = Scatter2D::new().with_data(&[-1.0, 2.0], &[3.0, -2.0], &[5.0, 10.0]);
        let (min, max) = flat.bounds().expect("non-empty");
        assert_eq!((min.x, min.y, min.z), (-1.0, -2.0, 0.0));
        assert_eq!((max.x, max.y, max.z), (2.0, 3.0, 0.0));
        // Height map: z spans the value range.
        let (min, max) = flat.with_height_map(true).bounds().expect("non-empty");
        assert_eq!((min.z, max.z), (5.0, 10.0));
    }

    // A flat, camera-facing triangle in the z=0 plane (CCW seen from +z).
    fn flat_tri() -> [[f32; 3]; 3] {
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
    }

    #[test]
    fn mesh_triangles_mode_emits_one_triangle_with_flat_normal() {
        let [a, b, c] = flat_tri();
        let mut m = Mesh3D::new();
        assert!(m.set_data(
            &[a, b, c],
            MeshColor::Uniform(Color32::from_rgb(255, 0, 0)),
            None,
            MeshDrawMode::Triangles,
            None,
        ));

        let mut g = Scene3dGeometry::new();
        m.append_to(&mut g);

        // Three mesh vertices (one triangle).
        assert_eq!(g.meshes.len(), 3);
        // No normals supplied → geometric flat normal (b−a)×(c−a) = +z, unit.
        for v in &g.meshes {
            assert_eq!(v.normal, [0.0, 0.0, 1.0]);
            assert_eq!(
                v.color,
                egui::Rgba::from(Color32::from_rgb(255, 0, 0)).to_array()
            );
        }
        assert_eq!(g.meshes[1].pos, b);
    }

    #[test]
    fn mesh_set_data_rejects_inconsistent_attributes() {
        let [a, b, c] = flat_tri();
        let mut m = Mesh3D::new();
        // Per-vertex colours shorter than the vertices.
        assert!(!m.set_data(
            &[a, b, c],
            MeshColor::PerVertex(vec![Color32::RED, Color32::GREEN]),
            None,
            MeshDrawMode::Triangles,
            None,
        ));
        // Normals not matching the vertex count.
        assert!(!m.set_data(
            &[a, b, c],
            MeshColor::Uniform(Color32::WHITE),
            Some(&[[0.0, 0.0, 1.0]]),
            MeshDrawMode::Triangles,
            None,
        ));
        // Index out of range.
        assert!(!m.set_data(
            &[a, b, c],
            MeshColor::Uniform(Color32::WHITE),
            None,
            MeshDrawMode::Triangles,
            Some(&[0, 1, 3]),
        ));
        assert!(m.is_empty(), "rejected data must not be partially stored");
        // A consistent per-vertex set is accepted.
        assert!(m.set_data(
            &[a, b, c],
            MeshColor::PerVertex(vec![Color32::RED, Color32::GREEN, Color32::BLUE]),
            Some(&[[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]]),
            MeshDrawMode::Triangles,
            Some(&[0, 1, 2]),
        ));
        assert_eq!(m.len(), 3);
    }

    #[test]
    fn mesh_strip_and_fan_expand_to_triangle_lists() {
        // Four collinear-in-index vertices; strip → 2 tris, fan → 2 tris.
        let p = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];

        let mut strip = Scene3dGeometry::new();
        Mesh3D::new()
            .with_data(
                &p,
                MeshColor::Uniform(Color32::WHITE),
                None,
                MeshDrawMode::TriangleStrip,
                None,
            )
            .append_to(&mut strip);
        // strip over 4 verts → (0,1,2),(1,2,3) → 2 triangles → 6 vertices.
        assert_eq!(strip.meshes.len(), 6);
        // Second triangle is vertices 1,2,3.
        assert_eq!(strip.meshes[3].pos, p[1]);
        assert_eq!(strip.meshes[4].pos, p[2]);
        assert_eq!(strip.meshes[5].pos, p[3]);

        let mut fan = Scene3dGeometry::new();
        Mesh3D::new()
            .with_data(
                &p,
                MeshColor::Uniform(Color32::WHITE),
                None,
                MeshDrawMode::Fan,
                None,
            )
            .append_to(&mut fan);
        // fan over 4 verts → (0,1,2),(0,2,3) → 2 triangles → 6 vertices.
        assert_eq!(fan.meshes.len(), 6);
        assert_eq!(fan.meshes[3].pos, p[0]); // shared apex
        assert_eq!(fan.meshes[4].pos, p[2]);
        assert_eq!(fan.meshes[5].pos, p[3]);
    }

    #[test]
    fn mesh_indices_unindex_before_expansion() {
        // Two stored vertices reused by indices to form one triangle.
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let mut g = Scene3dGeometry::new();
        Mesh3D::new()
            .with_data(
                &p,
                MeshColor::Uniform(Color32::WHITE),
                None,
                MeshDrawMode::Triangles,
                Some(&[0, 1, 0]),
            )
            .append_to(&mut g);
        assert_eq!(g.meshes.len(), 3);
        assert_eq!(g.meshes[0].pos, p[0]);
        assert_eq!(g.meshes[1].pos, p[1]);
        assert_eq!(g.meshes[2].pos, p[0]);
    }

    #[test]
    fn colormap_mesh_colours_vertices_through_the_colormap() {
        let [a, b, c] = flat_tri();
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 2.0);
        let mut m = ColormapMesh3D::new().with_colormap(cmap.clone());
        assert!(m.set_data(
            &[a, b, c],
            &[0.0, 1.0, 2.0],
            None,
            MeshDrawMode::Triangles,
            None
        ));

        let mut g = Scene3dGeometry::new();
        m.append_to(&mut g);
        assert_eq!(g.meshes.len(), 3);

        let expect = |v: f64| {
            let [r, gg, bb, al] = cmap.color_at(v);
            egui::Rgba::from(Color32::from_rgba_unmultiplied(r, gg, bb, al)).to_array()
        };
        assert_eq!(g.meshes[0].color, expect(0.0));
        assert_eq!(g.meshes[2].color, expect(2.0));
        assert_ne!(g.meshes[0].color, g.meshes[2].color);
        // No normals → flat +z normal for the camera-facing triangle.
        assert_eq!(g.meshes[0].normal, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn colormap_mesh_rejects_value_length_mismatch_and_autoscales() {
        let [a, b, c] = flat_tri();
        let mut m = ColormapMesh3D::new();
        assert!(!m.set_data(&[a, b, c], &[0.0, 1.0], None, MeshDrawMode::Triangles, None));
        assert!(m.is_empty());
        assert!(m.set_data(
            &[a, b, c],
            &[-3.0, 0.0, 7.0],
            None,
            MeshDrawMode::Triangles,
            None
        ));
        let (vmin, vmax) = m.autoscale_colormap();
        assert_eq!((vmin, vmax), (-3.0, 7.0));
    }

    fn bounds_close(got: (Vec3, Vec3), min: [f32; 3], max: [f32; 3]) {
        let eps = 1e-4;
        let (g_min, g_max) = got;
        for (a, b) in [(g_min.x, min[0]), (g_min.y, min[1]), (g_min.z, min[2])] {
            assert!((a - b).abs() < eps, "min {a} vs {b}");
        }
        for (a, b) in [(g_max.x, max[0]), (g_max.y, max[1]), (g_max.z, max[2])] {
            assert!((a - b).abs() < eps, "max {a} vs {b}");
        }
    }

    #[test]
    fn box3d_default_is_a_centred_unit_cube() {
        let b = Box3D::new();
        let mut g = Scene3dGeometry::new();
        b.append_to(&mut g);
        // 4 side segments × 12 vertices = 48 vertices (16 triangles).
        assert_eq!(g.meshes.len(), 48);
        // A unit box centred at the origin spans ±0.5 on each axis.
        bounds_close(
            b.bounds().expect("box bounds"),
            [-0.5, -0.5, -0.5],
            [0.5, 0.5, 0.5],
        );
        assert_eq!(b.size(), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn box3d_rejects_bad_colour_count_and_tiles_per_position() {
        let mut b = Box3D::new();
        // Two positions but three colours → invalid.
        assert!(!b.set_data(
            [1.0, 1.0, 1.0],
            &[Color32::RED, Color32::GREEN, Color32::BLUE],
            &[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
            (0.0, [0.0, 0.0, 0.0]),
        ));
        // One colour shared across two boxes → valid, doubles the vertex count.
        assert!(b.set_data(
            [1.0, 1.0, 1.0],
            &[Color32::RED],
            &[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
            (0.0, [0.0, 0.0, 0.0]),
        ));
        let mut g = Scene3dGeometry::new();
        b.append_to(&mut g);
        assert_eq!(g.meshes.len(), 96);
        // The two boxes span x from −0.5 (first box) to 3.5 (second centre +0.5).
        bounds_close(
            b.bounds().expect("bounds"),
            [-0.5, -0.5, -0.5],
            [3.5, 0.5, 0.5],
        );
    }

    #[test]
    fn cylinder3d_default_has_radial_side_normals() {
        let c = Cylinder3D::new();
        let mut g = Scene3dGeometry::new();
        c.append_to(&mut g);
        // 20 faces × 12 vertices = 240.
        assert_eq!(g.meshes.len(), 240);
        bounds_close(
            c.bounds().expect("cyl bounds"),
            [-1.0, -1.0, -0.5],
            [1.0, 1.0, 0.5],
        );
        // Smooth sides: the first side vertex (wedge index 3, segment 0) gets the
        // radial normal c2−c1 = (radius, 0, 0) = (1, 0, 0), not a faceted normal.
        assert_eq!(g.meshes[3].normal, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn hexagon3d_default_spans_its_hexagonal_footprint() {
        let h = Hexagon3D::new();
        let mut g = Scene3dGeometry::new();
        h.append_to(&mut g);
        // 6 faces × 12 vertices = 72.
        assert_eq!(g.meshes.len(), 72);
        // Vertices at 0°,60°,…,300°: x ∈ [−1, 1], y ∈ [−sin60°, sin60°].
        let s60 = (std::f32::consts::TAU / 6.0).sin();
        bounds_close(
            h.bounds().expect("hex bounds"),
            [-1.0, -s60, -0.5],
            [1.0, s60, 0.5],
        );
        assert_eq!((h.radius(), h.height()), (1.0, 1.0));
    }

    #[test]
    fn cylinder3d_face_count_controls_resolution() {
        let mut c = Cylinder3D::new();
        assert!(c.set_data(
            2.0,
            4.0,
            &[Color32::WHITE],
            8,
            &[[0.0, 0.0, 0.0]],
            (0.0, [0.0, 0.0, 0.0]),
        ));
        let mut g = Scene3dGeometry::new();
        c.append_to(&mut g);
        assert_eq!(g.meshes.len(), 8 * 12);
        bounds_close(
            c.bounds().expect("bounds"),
            [-2.0, -2.0, -2.0],
            [2.0, 2.0, 2.0],
        );
    }

    #[test]
    fn image_data3d_builds_a_colormapped_layer() {
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 3.0);
        let mut img = ImageData3D::new().with_colormap(cmap.clone());
        // 2×2 image, row-major.
        assert!(img.set_data(&[0.0, 1.0, 2.0, 3.0], 2, 2));
        assert_eq!(img.dimensions(), (2, 2));

        let mut g = Scene3dGeometry::new();
        img.append_to(&mut g);
        assert_eq!(g.images.len(), 1);
        let layer = &g.images[0];
        assert_eq!((layer.width, layer.height), (2, 2));
        assert_eq!(layer.pixels.len(), 2 * 2 * 4);

        // Each pixel is the colormap lookup, premultiplied-linear.
        let expect = |v: f64| {
            let [r, gg, b, a] = cmap.color_at(v);
            premul_linear_rgba8(Color32::from_rgba_unmultiplied(r, gg, b, a))
        };
        assert_eq!(&layer.pixels[0..4], &expect(0.0)); // (row0,col0)
        assert_eq!(&layer.pixels[12..16], &expect(3.0)); // (row1,col1)
        assert_ne!(&layer.pixels[0..4], &layer.pixels[12..16]);
    }

    #[test]
    fn image_data3d_rejects_size_mismatch_and_bounds_follow_origin_scale() {
        let mut img = ImageData3D::new();
        assert!(!img.set_data(&[0.0, 1.0, 2.0], 2, 2));
        assert!(img.is_empty());
        assert!(img.bounds().is_none());

        let img = ImageData3D::new()
            .with_data(&[0.0; 6], 3, 2)
            .with_origin([10.0, 20.0, -1.0])
            .with_scale([2.0, 5.0]);
        // Quad spans origin → origin + (w·sx, h·sy) at z = origin.z.
        let (min, max) = img.bounds().expect("bounds");
        assert_eq!((min.x, min.y, min.z), (10.0, 20.0, -1.0));
        assert_eq!(
            (max.x, max.y, max.z),
            (10.0 + 3.0 * 2.0, 20.0 + 2.0 * 5.0, -1.0)
        );
    }

    #[test]
    fn image_rgba3d_passes_pixels_through_premultiplied() {
        let cols = [Color32::RED, Color32::GREEN, Color32::BLUE, Color32::WHITE];
        let mut img = ImageRgba3D::new();
        assert!(img.set_data(&cols, 2, 2));

        let mut g = Scene3dGeometry::new();
        img.append_to(&mut g);
        assert_eq!(g.images.len(), 1);
        let layer = &g.images[0];
        assert_eq!((layer.width, layer.height), (2, 2));
        for (i, &c) in cols.iter().enumerate() {
            assert_eq!(&layer.pixels[i * 4..i * 4 + 4], &premul_linear_rgba8(c));
        }
    }

    #[test]
    fn image_rgba3d_rejects_size_mismatch() {
        let mut img = ImageRgba3D::new();
        assert!(!img.set_data(&[Color32::RED, Color32::GREEN], 2, 2));
        assert!(img.is_empty());
        assert!(img.set_data(&[Color32::RED; 4], 2, 2));
        assert_eq!(img.dimensions(), (2, 2));
    }

    #[test]
    fn height_map_data_emits_one_square_point_per_pixel() {
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 3.0);
        let heights = [0.0_f32, 1.0, 2.0, 3.0]; // 2×2 field
        let mut hm = HeightMapData::new().with_colormap(cmap.clone());
        assert!(hm.set_data(&heights, 2, 2));
        assert!(hm.set_colormapped_data(&[0.0, 1.0, 2.0, 3.0], 2, 2));

        let mut g = Scene3dGeometry::new();
        hm.append_to(&mut g);
        assert_eq!(g.points.len(), 4);
        for p in &g.points {
            assert_eq!(p.size, 1.0);
            assert_eq!(p.marker, PointMarker::Square.id());
        }
        // Point (row=1, col=1) — index row*width+col = 3 — sits at world (1, 1, 3).
        let p11 = &g.points[3];
        assert_eq!(p11.pos, [1.0, 1.0, 3.0]);
        let expect = |v: f64| {
            let [r, gg, b, a] = cmap.color_at(v);
            egui::Rgba::from(Color32::from_rgba_unmultiplied(r, gg, b, a)).to_array()
        };
        assert_eq!(g.points[0].color, expect(0.0));
        assert_eq!(p11.color, expect(3.0));
    }

    #[test]
    fn height_map_data_empty_without_both_fields_and_bounds_from_heights() {
        let mut hm = HeightMapData::new();
        assert!(hm.set_data(&[0.0, 5.0, 2.0, 1.0], 2, 2));
        // Height field set, no colour data → draws nothing, but has spatial bounds.
        assert!(hm.is_empty());
        let mut g = Scene3dGeometry::new();
        hm.append_to(&mut g);
        assert!(g.points.is_empty());
        let (min, max) = hm.bounds().expect("bounds from heights");
        assert_eq!((min.x, min.y, min.z), (0.0, 0.0, 0.0)); // z min = 0.0
        assert_eq!((max.x, max.y, max.z), (1.0, 1.0, 5.0)); // grid 0..1, z max = 5.0
    }

    #[test]
    fn height_map_data_resamples_columns_by_width() {
        // 4×2 height field, 2×2 colour data: columns 0,1 → colour col 0; 2,3 → col 1.
        // This distinguishes width-based resample (correct) from silx's
        // height-based column indexing.
        let cmap = Colormap::new(ColormapName::Viridis, 0.0, 1.0);
        let heights = [0.0_f32; 8]; // 4 wide × 2 tall
        // colour data 2×2: col 0 = value 0.0, col 1 = value 1.0 (both rows).
        let values = [0.0, 1.0, 0.0, 1.0];
        let hm = HeightMapData::new()
            .with_colormap(cmap.clone())
            .with_data(&heights, 4, 2)
            .with_colormapped_data(&values, 2, 2);

        let mut g = Scene3dGeometry::new();
        hm.append_to(&mut g);
        assert_eq!(g.points.len(), 8);

        let c0 = egui::Rgba::from({
            let [r, gg, b, a] = cmap.color_at(0.0);
            Color32::from_rgba_unmultiplied(r, gg, b, a)
        })
        .to_array();
        // Row 0: cols 0,1 sample value-col 0 (0.0); cols 2,3 sample value-col 1.
        assert_eq!(g.points[0].color, c0); // col 0
        assert_eq!(g.points[1].color, c0); // col 1 → still value-col 0 (width-based)
        assert_ne!(g.points[2].color, c0); // col 2 → value-col 1
    }

    #[test]
    fn height_map_rgba_colours_points_directly() {
        let heights = [0.0_f32, 1.0, 2.0, 3.0];
        let cols = [Color32::RED, Color32::GREEN, Color32::BLUE, Color32::WHITE];
        let mut hm = HeightMapRGBA::new();
        assert!(hm.set_data(&heights, 2, 2));
        assert!(hm.set_color_data(&cols, 2, 2));

        let mut g = Scene3dGeometry::new();
        hm.append_to(&mut g);
        assert_eq!(g.points.len(), 4);
        for (i, &c) in cols.iter().enumerate() {
            assert_eq!(g.points[i].color, egui::Rgba::from(c).to_array());
            assert_eq!(g.points[i].marker, PointMarker::Square.id());
        }
        assert_eq!(g.points[3].pos, [1.0, 1.0, 3.0]);
    }

    // --- ScalarField3D / Isosurface (P2.1b) ---

    /// A central high block in a 5×5×5 field at level 0.5 (rest 0).
    fn blob_field() -> (Vec<f32>, usize, usize, usize) {
        let (d, h, w) = (5usize, 5usize, 5usize);
        let mut data = vec![0.0f32; d * h * w];
        for z in 1..4 {
            for y in 1..4 {
                for x in 1..4 {
                    data[(z * h + y) * w + x] = 1.0;
                }
            }
        }
        (data, d, h, w)
    }

    #[test]
    fn scalar_field_rejects_bad_shape() {
        let mut sf = ScalarField3D::new();
        // Wrong length.
        assert!(!sf.set_data(&[0.0; 7], 2, 2, 2));
        // A dimension < 2 (silx asserts min(shape) >= 2).
        assert!(!sf.set_data(&[0.0; 2], 1, 2, 1));
        assert!(sf.is_empty());
        // Valid.
        assert!(sf.set_data(&[0.0; 8], 2, 2, 2));
        assert_eq!(sf.dimensions(), (2, 2, 2));
    }

    #[test]
    fn scalar_field_data_range_and_bounds() {
        let (data, d, h, w) = blob_field();
        let sf = ScalarField3D::new().with_data(&data, d, h, w);
        let (min, min_pos, max) = sf.data_range().expect("range");
        assert_eq!(min, 0.0);
        assert_eq!(max, 1.0);
        assert_eq!(min_pos, 1.0, "smallest positive sample is 1.0");
        // Volume box (0,0,0)..(width,height,depth).
        let (lo, hi) = sf.bounds().expect("bounds");
        assert_eq!(lo.to_array(), [0.0, 0.0, 0.0]);
        assert_eq!(hi.to_array(), [5.0, 5.0, 5.0]);
    }

    #[test]
    fn data_range_min_positive_nan_when_no_positive() {
        let sf = ScalarField3D::new().with_data(&[-1.0; 8], 2, 2, 2);
        let (min, min_pos, max) = sf.data_range().unwrap();
        assert_eq!(min, -1.0);
        assert_eq!(max, -1.0);
        assert!(min_pos.is_nan(), "no positive sample → NaN min positive");
    }

    #[test]
    fn isosurfaces_are_field_children_that_can_be_added_and_removed() {
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        let a = rig.add_iso(Isosurface::new(0.5, Color32::RED));
        let b = rig.add_iso(Isosurface::new(0.25, DEFAULT_ISOSURFACE_COLOR));
        assert_eq!(rig.tree.parent(a), Some(rig.field));
        let isos = rig.isos();
        assert_eq!(isos.len(), 2);
        assert_eq!(isos[0].1.level(), 0.5);
        assert_eq!(isos[1].1.color(), DEFAULT_ISOSURFACE_COLOR);

        rig.tree.item_mut::<Isosurface>(a).unwrap().set_level(0.75);
        assert_eq!(rig.isos()[0].1.level(), 0.75);

        assert!(rig.tree.remove(b));
        assert_eq!(rig.isos().len(), 1);
        assert!(rig.tree.remove(a));
        assert!(rig.isos().is_empty());
    }

    #[test]
    fn auto_level_function_is_readable_until_a_fixed_level_replaces_it() {
        fn mean(d: &[f32]) -> f32 {
            d.iter().sum::<f32>() / d.len() as f32
        }
        let mut iso = Isosurface::new_auto(mean, Color32::RED);
        let f = iso.auto_level_function().expect("auto function");
        assert_eq!(f(&[1.0, 3.0]), 2.0);
        iso.set_level(5.0);
        assert!(iso.auto_level_function().is_none());
    }

    #[test]
    fn auto_level_resolves_when_the_child_joins_and_when_the_data_changes() {
        let (data, d, h, w) = blob_field();
        let expect = mean_plus_std(&data);
        assert!(expect.is_finite() && expect > 0.0);

        // Added before data → NaN until the field has data, then resolved.
        let mut rig = Rig::new(ScalarField3D::new());
        rig.add_iso(Isosurface::new_auto(
            mean_plus_std,
            DEFAULT_ISOSURFACE_COLOR,
        ));
        assert!(rig.isos()[0].1.level().is_nan());
        assert!(rig.field_mut().set_data(&data, d, h, w));
        let iso = rig.isos()[0].1;
        assert!((iso.level() - expect).abs() < 1e-6);
        assert!(iso.is_auto_level());

        // Added after data → resolved on the next sync.
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        rig.add_iso(Isosurface::new_auto(
            mean_plus_std,
            DEFAULT_ISOSURFACE_COLOR,
        ));
        assert!((rig.isos()[0].1.level() - expect).abs() < 1e-6);
    }

    #[test]
    fn mean_plus_std_ignores_non_finite_and_empty() {
        assert!(mean_plus_std(&[]).is_nan());
        assert!(mean_plus_std(&[f32::NAN, f32::INFINITY]).is_nan());
        // Constant field: std 0 → level == the constant.
        assert!((mean_plus_std(&[2.0, 2.0, 2.0]) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn isosurface_emits_swapped_offset_triangles() {
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        rig.add_iso(Isosurface::new(0.5, DEFAULT_ISOSURFACE_COLOR));
        let g = rig.geometry();

        // The closed surface of a 3×3×3 block has triangles (3 mesh vertices each).
        assert!(!g.meshes.is_empty(), "isosurface produced triangles");
        assert_eq!(g.meshes.len() % 3, 0, "triangles");

        let gold = egui::Rgba::from(DEFAULT_ISOSURFACE_COLOR).to_array();
        // All vertices: gold colour, inside the volume box, unit normals.
        for v in &g.meshes {
            assert_eq!(v.color, gold);
            for k in 0..3 {
                assert!(
                    v.pos[k] >= 0.0 && v.pos[k] <= 5.0,
                    "inside box: {:?}",
                    v.pos
                );
            }
            let n = v.normal;
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-4, "unit normal, got {len}");
        }
        // The block spans index [1,3]; crossings sit at 0.5 and 3.5 → world
        // [1.0, 4.0] after +0.5, so every coordinate is within [1.0, 4.0].
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in &g.meshes {
            for k in 0..3 {
                lo = lo.min(v.pos[k]);
                hi = hi.max(v.pos[k]);
            }
        }
        assert!(
            lo >= 1.0 - 1e-4 && hi <= 4.0 + 1e-4,
            "surface in [1,4]: {lo}..{hi}"
        );
    }

    #[test]
    fn hidden_isosurface_emits_no_geometry_but_keeps_level_and_colour() {
        // silx Item3D.setVisible(False) suppresses a surface's geometry while
        // keeping its level/colour; here the node carries the flag.
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        let id = rig.add_iso(Isosurface::new(0.5, DEFAULT_ISOSURFACE_COLOR));
        assert!(
            !rig.geometry().meshes.is_empty(),
            "visible surface emits triangles"
        );

        rig.tree.set_visible(id, false);
        let iso = rig.isos()[0].1;
        assert_eq!(iso.level(), 0.5);
        assert_eq!(iso.color(), DEFAULT_ISOSURFACE_COLOR);
        assert!(
            rig.geometry().meshes.is_empty(),
            "hidden surface emits no geometry"
        );
    }

    #[test]
    fn isosurfaces_are_drawn_from_the_highest_level_to_the_lowest() {
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        let low = Color32::RED;
        let high = Color32::BLUE;
        // Inserted low first: the draw order must still put the high one first.
        rig.add_iso(Isosurface::new(0.25, low));
        rig.add_iso(Isosurface::new(0.75, high));
        let g = rig.geometry();
        let first = egui::Rgba::from(high).to_array();
        let last = egui::Rgba::from(low).to_array();
        assert_eq!(g.meshes.first().unwrap().color, first);
        assert_eq!(g.meshes.last().unwrap().color, last);
    }

    #[test]
    fn non_finite_level_emits_nothing() {
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        rig.add_iso(Isosurface::new(f32::NAN, DEFAULT_ISOSURFACE_COLOR));
        let g = rig.geometry();
        assert!(g.meshes.is_empty(), "NaN level → no triangles");
    }

    #[test]
    fn cut_plane_hidden_by_default_emits_nothing() {
        let (data, d, h, w) = blob_field();
        let mut rig = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        assert!(!rig.tree.is_visible(rig.cut), "cut plane hidden by default");
        let g = rig.geometry();
        assert!(g.textured_meshes.is_empty(), "hidden cut plane → no mesh");
    }

    #[test]
    fn cut_plane_config_setters() {
        let mut sf = Rig::new(ScalarField3D::new());
        let cp = sf.cut_mut();
        cp.set_point(Vec3::new(1.0, 2.0, 3.0));
        cp.set_normal(Vec3::new(0.0, 0.0, 2.0)); // normalised to (0,0,1)
        cp.set_interpolation(ImageInterpolation::Nearest);
        cp.set_resolution(0); // clamps to ≥1
        assert_eq!(sf.cut().plane().point().to_array(), [1.0, 2.0, 3.0]);
        assert_eq!(sf.cut().plane().normal().to_array(), [0.0, 0.0, 1.0]);
        assert_eq!(sf.cut().interpolation(), ImageInterpolation::Nearest);
        assert_eq!(sf.cut().resolution(), 1);
    }

    #[test]
    fn plane_basis_is_orthonormal() {
        for n in [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.0, 2.0, 3.0).normalized(),
        ] {
            let (e1, e2) = plane_basis(n);
            assert!((e1.length() - 1.0).abs() < 1e-5, "e1 unit");
            assert!((e2.length() - 1.0).abs() < 1e-5, "e2 unit");
            assert!(e1.dot(n).abs() < 1e-5, "e1 ⟂ n");
            assert!(e2.dot(n).abs() < 1e-5, "e2 ⟂ n");
            assert!(e1.dot(e2).abs() < 1e-5, "e1 ⟂ e2");
        }
    }

    #[test]
    fn sample_field_value_nearest_and_linear() {
        // 2×2×2 field with distinct values: data[(z*2+y)*2+x] = index.
        let data: Vec<f32> = (0..8).map(|i| i as f32).collect();
        let (d, h, w) = (2usize, 2usize, 2usize);
        // Sample exactly at voxel centre (1,0,1) → world (1.5, 0.5, 1.5).
        let v = sample_field_value(
            &data,
            d,
            h,
            w,
            Vec3::new(1.5, 0.5, 1.5),
            ImageInterpolation::Nearest,
        );
        assert_eq!(v, data[h * w + 1]); // (z=1, y=0, x=1) → (1*h+0)*w+1
        // Midway between the two x-voxels at y=0, z=0: world x=1.0 → fx=0.5.
        let v = sample_field_value(
            &data,
            d,
            h,
            w,
            Vec3::new(1.0, 0.5, 0.5),
            ImageInterpolation::Linear,
        );
        assert!((v - 0.5).abs() < 1e-5, "midpoint trilinear, got {v}");
        // Clamp-to-edge: far outside the box → the far-corner voxel (1,1,1).
        let v = sample_field_value(
            &data,
            d,
            h,
            w,
            Vec3::new(99.0, 99.0, 99.0),
            ImageInterpolation::Nearest,
        );
        assert_eq!(v, data[7], "clamps to far-corner voxel");
    }

    #[test]
    fn visible_axis_cut_plane_emits_textured_mesh() {
        let (data, d, h, w) = blob_field(); // 5×5×5, central 3×3×3 block = 1.0
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        sf.with_cut(|cut, field| cut.autoscale_colormap(field));
        {
            let cp = sf.cut_mut();
            cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
            cp.set_point(Vec3::new(2.5, 2.5, 2.5));
            cp.set_resolution(16);
        }
        sf.show(true);
        let g = sf.geometry();
        assert_eq!(g.textured_meshes.len(), 1, "one cut-plane mesh");
        let m = &g.textured_meshes[0];
        // The z=2.5 plane ∩ the box is a square (4 contour verts) → fan = 2
        // triangles = 6 vertices.
        assert_eq!(m.vertices.len(), 6);
        assert_eq!(m.uvs.len(), 6);
        assert_eq!((m.width, m.height), (16, 16));
        assert_eq!(m.pixels.len(), 16 * 16 * 4, "res×res premultiplied RGBA8");
        // Every vertex lies on z=2.5 and the contour spans the full box face.
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for v in &m.vertices {
            assert!((v[2] - 2.5).abs() < 1e-4, "on the z=2.5 plane");
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        assert_eq!([lo[0], lo[1]], [0.0, 0.0]);
        assert_eq!([hi[0], hi[1]], [5.0, 5.0]);
    }

    #[test]
    fn cut_plane_discards_below_min_texels_when_display_off() {
        // R2-51: silx CutPlane.setDisplayValuesBelowMin(False) runs `if (value ==
        // 0.) { discard; }` on the normalized value, punching texels whose raw
        // value clamps to vmin (or below) out of the slice.
        let (data, d, h, w) = blob_field(); // background 0.0, central block 1.0
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        {
            let cp = sf.cut_mut();
            // vmin 0.5 → the 0.0 background (and the block/background trilinear
            // fringe below 0.5) normalizes to 0.
            cp.set_colormap(Colormap::new(ColormapName::Gray, 0.5, 1.0));
            cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
            cp.set_point(Vec3::new(2.5, 2.5, 2.5)); // z=2.5 slices the block
            cp.set_resolution(16);
        }
        sf.show(true);
        let transparent = |sf: &mut Rig| -> usize {
            let g = sf.geometry();
            g.textured_meshes[0]
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|c| c[3] == 0)
                .count()
        };
        // Default (display on): below-min texels are drawn opaque, none discarded.
        assert_eq!(
            transparent(&mut sf),
            0,
            "default draws below-min texels opaque"
        );
        sf.cut_mut().set_display_values_below_min(false);
        let holes = transparent(&mut sf);
        assert!(holes > 0, "below-min discard punches transparent texels");
        // The above-vmin block core stays opaque (not everything discarded).
        let g = sf.geometry();
        let opaque = g.textured_meshes[0]
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| c[3] == 255)
            .count();
        assert!(opaque > 0, "above-min block texels stay opaque");
    }

    #[test]
    fn cut_plane_discards_nan_under_log_and_sqrt_when_below_min_is_hidden() {
        // silx colormap GLSL: log and sqrt set `value = 0.0` for any input that
        // is not > 0 (NaN included), and the discard runs before the isnan test,
        // so NaN is dropped rather than drawn in nancolor.
        for norm in [Normalization::Log, Normalization::Sqrt] {
            let mut sf = Rig::new(ScalarField3D::new().with_data(&[f32::NAN; 64], 4, 4, 4));
            {
                let cp = sf.cut_mut();
                cp.set_colormap(
                    Colormap::new(ColormapName::Gray, 1.0, 10.0)
                        .with_normalization(norm)
                        .with_nan_color([255, 0, 0, 255]),
                );
                cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
                cp.set_point(Vec3::new(2.0, 2.0, 2.0));
                cp.set_resolution(8);
            }
            sf.show(true);
            let drawn = |sf: &mut Rig| {
                let g = sf.geometry();
                g.textured_meshes[0]
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|c| c[3] != 0)
                    .count()
            };
            assert_eq!(drawn(&mut sf), 64, "{norm:?}: nancolor drawn by default");
            sf.cut_mut().set_display_values_below_min(false);
            assert_eq!(drawn(&mut sf), 0, "{norm:?}: NaN discarded like silx");
        }
    }

    #[test]
    fn cut_plane_display_values_below_min_defaults_true() {
        // silx CutPlane default (volume.py:134-150).
        assert!(CutPlane::new().display_values_below_min());
    }

    #[test]
    fn autoscale_cut_plane_colormap_fits_data_range() {
        let (data, d, h, w) = blob_field();
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        let (vmin, vmax) = sf.with_cut(|cut, field| cut.autoscale_colormap(field));
        assert_eq!((vmin, vmax), (0.0, 1.0));
        assert_eq!(sf.cut().colormap().vmin, 0.0);
        assert_eq!(sf.cut().colormap().vmax, 1.0);
    }

    #[test]
    fn cut_plane_not_slicing_the_volume_emits_nothing() {
        let (data, d, h, w) = blob_field();
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        {
            let cp = sf.cut_mut();
            cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
            cp.set_point(Vec3::new(2.5, 2.5, 100.0)); // z=100, outside the box
        }
        sf.show(true);
        let g = sf.geometry();
        assert!(
            g.textured_meshes.is_empty(),
            "plane misses the volume → no mesh"
        );
        assert!(g.lines.is_empty(), "plane misses the volume → no stroke");
    }

    #[test]
    fn cut_plane_stroke_lies_on_the_transformed_outer_box_like_silx() {
        // silx ScalarFieldView on a (4, 5, 6) volume, scale (2, 3, 0.5),
        // translation (1, -1, 2), plane normal x: `_planeStroke.contourVertices`
        // are the corners of the plane ∩ outer data box in scene coordinates
        // (x = 5, y ∈ [-1, 14], z ∈ [2, 4]); the data plane's own stroke is off.
        let (d, h, w) = (4, 5, 6);
        let data = vec![0.0_f32; d * h * w];
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        sf.field_mut().transform_mut().set_scale(2.0, 3.0, 0.5);
        sf.field_mut()
            .transform_mut()
            .set_translation(1.0, -1.0, 2.0);
        {
            let cp = sf.cut_mut();
            cp.set_normal(Vec3::new(1.0, 0.0, 0.0));
            cp.set_point(Vec3::new(2.0, 1.0, 1.0));
        }
        sf.show(true);
        let g = sf.geometry();
        let key = |p: [f32; 3]| p.map(|v| (v * 1000.0).round() as i32);
        let mut got: Vec<[i32; 3]> = outline(&g).iter().map(|v| key(v.pos)).collect();
        got.sort_unstable();
        got.dedup();
        let mut want: Vec<[i32; 3]> = [
            [5.0, -1.0, 2.0],
            [5.0, 14.0, 2.0],
            [5.0, 14.0, 4.0],
            [5.0, -1.0, 4.0],
        ]
        .map(key)
        .to_vec();
        want.sort_unstable();
        assert_eq!(got, want);
        assert_eq!(outline(&g).len(), 8, "one closed loop, no second stroke");
    }

    #[test]
    fn visible_cut_plane_emits_white_contour_stroke() {
        // silx PlaneInGroup: the visible plane draws its plane/box intersection
        // as a closed white line loop (primitives.py:1082-1126).
        let (data, d, h, w) = blob_field(); // 5×5×5
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        {
            let cp = sf.cut_mut();
            cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
            cp.set_point(Vec3::new(2.5, 2.5, 2.5));
        }
        sf.show(true);
        assert!(sf.cut().is_stroke_visible(), "stroke on by default");
        assert_eq!(sf.cut().stroke_color(), Color32::WHITE);

        let g = sf.geometry();
        // z=2.5 ∩ box = a square → 4 contour vertices → 4 loop segments.
        assert_eq!(outline(&g).len(), 8, "4 closed-loop segments, 2 verts each");
        let white = egui::Rgba::from(Color32::WHITE).to_array();
        for v in &outline(&g) {
            assert_eq!(v.color, white, "stroke is white by default");
            assert!((v.pos[2] - 2.5).abs() < 1e-4, "stroke lies on the plane");
        }
        // Closed loop: every endpoint appears exactly twice.
        let mut counts: Vec<([i32; 3], usize)> = Vec::new();
        for v in &outline(&g) {
            let key = [0, 1, 2].map(|k| (v.pos[k] * 1024.0).round() as i32);
            match counts.iter_mut().find(|(p, _)| *p == key) {
                Some((_, n)) => *n += 1,
                None => counts.push((key, 1)),
            }
        }
        assert_eq!(counts.len(), 4, "four distinct corners");
        assert!(
            counts.iter().all(|&(_, n)| n == 2),
            "each corner shared by two segments (closed loop): {counts:?}"
        );
    }

    #[test]
    fn cut_plane_stroke_color_and_visibility_api() {
        let (data, d, h, w) = blob_field();
        let mut sf = Rig::new(ScalarField3D::new().with_data(&data, d, h, w));
        {
            let cp = sf.cut_mut();
            cp.set_normal(Vec3::new(0.0, 0.0, 1.0));
            cp.set_point(Vec3::new(2.5, 2.5, 2.5));
            cp.set_stroke_color(Color32::RED); // ScalarFieldView.setStrokeColor
        }
        sf.show(true);
        let g = sf.geometry();
        let red = egui::Rgba::from(Color32::RED).to_array();
        assert!(!outline(&g).is_empty());
        assert!(outline(&g).iter().all(|v| v.color == red));

        // strokeVisible = False suppresses the contour but keeps the slice.
        sf.cut_mut().set_stroke_visible(false);
        let g2 = sf.geometry();
        assert!(outline(&g2).is_empty(), "stroke hidden → no loop");
        assert_eq!(g2.textured_meshes.len(), 1, "slice still drawn");

        // Hidden plane: neither slice nor stroke.
        sf.cut_mut().set_stroke_visible(true);
        sf.show(false);
        let g3 = sf.geometry();
        assert!(outline(&g3).is_empty() && g3.textured_meshes.is_empty());
    }

    /// A 2×2×2 complex field with one distinctive sample (`3 + 4i`) so each
    /// projection is checkable; the rest are zero.
    fn complex_field() -> (Vec<f32>, Vec<f32>, usize, usize, usize) {
        let (d, h, w) = (2usize, 2usize, 2usize);
        let mut re = vec![0.0f32; d * h * w];
        let mut im = vec![0.0f32; d * h * w];
        re[0] = 3.0;
        im[0] = 4.0;
        (re, im, d, h, w)
    }

    /// A complex field in a tree with its hidden cut-plane child.
    struct CRig {
        tree: SceneTree,
        field: ItemId,
        cut: ItemId,
    }

    impl CRig {
        fn new(field: ComplexField3D) -> Self {
            let mut tree = SceneTree::new();
            let field = tree.add_to_root(field);
            let cut = tree.children(field)[0];
            CRig { tree, field, cut }
        }
        fn field(&mut self) -> &ComplexField3D {
            self.tree.sync_children();
            self.tree.item(self.field).unwrap()
        }
        fn cut(&mut self) -> &ComplexCutPlane {
            self.tree.sync_children();
            self.tree.item(self.cut).unwrap()
        }
        fn cut_mut(&mut self) -> &mut ComplexCutPlane {
            self.tree.item_mut(self.cut).unwrap()
        }
        fn add_iso(&mut self, level: f32) -> ItemId {
            self.tree
                .add(self.field, Isosurface::new(level, DEFAULT_ISOSURFACE_COLOR))
                .unwrap()
        }
        fn add_colormapped(&mut self, iso: ComplexIsosurface) -> ItemId {
            self.tree.add(self.field, iso).unwrap()
        }
        fn colormapped(&mut self) -> Vec<&ComplexIsosurface> {
            self.tree.sync_children();
            self.tree
                .children(self.field)
                .into_iter()
                .filter_map(|id| self.tree.item::<ComplexIsosurface>(id))
                .collect()
        }
        fn isos(&self) -> usize {
            self.tree
                .children(self.field)
                .into_iter()
                .filter(|&id| self.tree.item::<Isosurface>(id).is_some())
                .count()
        }
        fn geometry(&mut self) -> Scene3dGeometry {
            self.tree.sync_children();
            self.tree.geometry()
        }
        fn set_mode(&mut self, mode: ComplexMode) -> bool {
            self.tree.set_complex_mode(self.field, mode)
        }
    }

    #[test]
    fn complex_mode_projections() {
        // 3 + 4i: |z| = 5, |z|² = 25, phase = atan2(4,3), re = 3, im = 4.
        assert_eq!(ComplexMode::Absolute.to_scalar(3.0, 4.0), 5.0);
        assert_eq!(ComplexMode::SquareAmplitude.to_scalar(3.0, 4.0), 25.0);
        assert_eq!(ComplexMode::Real.to_scalar(3.0, 4.0), 3.0);
        assert_eq!(ComplexMode::Imaginary.to_scalar(3.0, 4.0), 4.0);
        assert!((ComplexMode::Phase.to_scalar(3.0, 4.0) - 4.0f32.atan2(3.0)).abs() < 1e-6);
        // The two hue-display modes have no scalar (project to 0.0).
        assert_eq!(ComplexMode::AmplitudePhase.to_scalar(3.0, 4.0), 0.0);
    }

    /// silx `ComplexField3D.getData(mode=...)` / `getDataRange(mode)` of the
    /// 2×2×2 field `[3+4j, -1, -2j, -3-3j, 1+1j, 0, 2-1j, -0.5+0.25j]`.
    #[test]
    fn complex_field_modes_match_silx_numbers() {
        let re = [3.0, -1.0, 0.0, -3.0, 1.0, 0.0, 2.0, -0.5];
        let im = [4.0, 0.0, -2.0, -3.0, 1.0, 0.0, -1.0, 0.25];
        let cf = ComplexField3D::new().with_data(&re, &im, 2, 2, 2);
        type Case = (ComplexMode, [f32; 8], (f32, f32, f32));
        let cases: [Case; 5] = [
            (ComplexMode::Real, re, (-3.0, 1.0, 3.0)),
            (ComplexMode::Imaginary, im, (-3.0, 0.25, 4.0)),
            (
                ComplexMode::Absolute,
                [
                    5.0,
                    1.0,
                    2.0,
                    4.242_640_5,
                    std::f32::consts::SQRT_2,
                    0.0,
                    2.236_068,
                    0.559_017,
                ],
                (0.0, 0.559_017, 5.0),
            ),
            (
                ComplexMode::Phase,
                [
                    0.927_295_2,
                    std::f32::consts::PI,
                    -1.570_796_4,
                    -2.356_194_5,
                    std::f32::consts::FRAC_PI_4,
                    0.0,
                    -0.463_647_63,
                    2.677_945,
                ],
                (
                    -2.356_194_5,
                    std::f32::consts::FRAC_PI_4,
                    std::f32::consts::PI,
                ),
            ),
            // numpy: `abs(z) ** 2` squares the float32 amplitude.
            (
                ComplexMode::SquareAmplitude,
                [25.0, 1.0, 4.0, 17.999_998, 1.999_999_9, 0.0, 5.0, 0.3125],
                (0.0, 0.3125, 25.0),
            ),
        ];
        for (mode, want, range) in cases {
            let got = cf.projected_data(mode).unwrap();
            if matches!(mode, ComplexMode::Phase | ComplexMode::SquareAmplitude) {
                // f32 `atan2` differs by one ulp between libm and numpy, and
                // `ComplexMode::to_scalar` (core/complex.rs, shared with the 2D
                // views) squares `re² + im²` where numpy squares the rounded
                // amplitude: 18 vs 17.999998.
                for (g, w) in got.iter().zip(want) {
                    assert!((g - w).abs() <= 2.5e-6, "{mode:?} {g} vs {w}");
                }
                continue;
            }
            assert_eq!(got, want, "{mode:?} data");
            assert_eq!(cf.data_range_for(mode), Some(range), "{mode:?} range");
        }
    }

    #[test]
    fn complex_field_rejects_bad_shape() {
        let mut cf = ComplexField3D::new();
        // re/im length disagree.
        assert!(!cf.set_data(&[0.0; 8], &[0.0; 7], 2, 2, 2));
        // Wrong length for the dims.
        assert!(!cf.set_data(&[0.0; 7], &[0.0; 7], 2, 2, 2));
        // A dimension < 2.
        assert!(!cf.set_data(&[0.0; 2], &[0.0; 2], 1, 2, 1));
        assert!(cf.is_empty());
        // Valid.
        assert!(cf.set_data(&[0.0; 8], &[0.0; 8], 2, 2, 2));
        assert_eq!(cf.dimensions(), (2, 2, 2));
    }

    #[test]
    fn complex_field_projects_into_inner_field_per_mode() {
        let (re, im, d, h, w) = complex_field();
        let cf = ComplexField3D::new().with_data(&re, &im, d, h, w);
        // Default amplitude: sample 0 → 5, the rest 0 → range (0, 5, 5).
        assert_eq!(cf.complex_mode(), ComplexMode::Absolute);
        assert_eq!(cf.data()[0], 5.0);
        assert_eq!(
            cf.data_range_for(ComplexMode::Absolute),
            Some((0.0, 5.0, 5.0))
        );
        assert_eq!(
            cf.data_range_for(ComplexMode::SquareAmplitude),
            Some((0.0, 25.0, 25.0))
        );
        // projected_data is independent of the current mode.
        assert_eq!(cf.projected_data(ComplexMode::Real).unwrap()[0], 3.0);
        assert_eq!(cf.projected_data(ComplexMode::Imaginary).unwrap()[0], 4.0);
    }

    #[test]
    fn set_complex_mode_reprojects_and_clears_isosurfaces() {
        let (re, im, d, h, w) = complex_field();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, d, h, w));
        rig.add_iso(2.0);
        assert_eq!(rig.isos(), 1);
        assert_eq!(rig.field().data()[0], 5.0); // amplitude

        // Switching mode reprojects the field and clears the iso-surfaces.
        assert!(rig.set_mode(ComplexMode::SquareAmplitude));
        assert_eq!(rig.field().complex_mode(), ComplexMode::SquareAmplitude);
        assert_eq!(rig.field().data()[0], 25.0);
        assert_eq!(rig.isos(), 0, "mode change clears iso-surfaces (silx)");

        // Same-mode set is a no-op (keeps any newly added iso-surfaces).
        rig.add_iso(10.0);
        assert!(!rig.set_mode(ComplexMode::SquareAmplitude));
        assert_eq!(rig.isos(), 1, "unchanged mode is a no-op");
    }

    #[test]
    fn complex_field_cut_plane_persists_across_mode_change() {
        let (re, im, d, h, w) = complex_field();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, d, h, w));
        rig.tree.set_visible(rig.cut, true);
        rig.set_mode(ComplexMode::Phase);
        assert!(rig.tree.contains(rig.cut));
        assert!(
            rig.tree.is_visible(rig.cut),
            "the cut plane survives a mode change (only iso-surfaces are cleared)"
        );
    }

    /// A 3×3×3 complex field with `re = z` and `im = x`, so the projections have
    /// distinct spatial structure and ranges: `Real = z ∈ [0, 2]`,
    /// `Imaginary = x ∈ [0, 2]`, `Absolute = sqrt(z² + x²) ∈ [0, √8]`.
    fn ramp_complex_3() -> (Vec<f32>, Vec<f32>) {
        let (d, h, w) = (3usize, 3usize, 3usize);
        let mut re = vec![0.0f32; d * h * w];
        let mut im = vec![0.0f32; d * h * w];
        for z in 0..d {
            for y in 0..h {
                for x in 0..w {
                    re[(z * h + y) * w + x] = z as f32;
                    im[(z * h + y) * w + x] = x as f32;
                }
            }
        }
        (re, im)
    }

    fn real_iso(colormap: Colormap) -> ComplexIsosurface {
        ComplexIsosurface::new(
            1.5,
            ComplexMode::Real,
            colormap,
            Color32::from_rgba_unmultiplied(0, 0, 0, 128),
        )
    }

    #[test]
    fn colormapped_iso_colormap_tracks_its_own_colour_mode() {
        // R2-49: an iso-surface's geometry is the field mode (Absolute), but its
        // colour comes from its own mode. An autoscale colormap must range over
        // the COLOUR mode's data (Real, 0..2), not the field mode (Absolute).
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.add_colormapped(real_iso(Colormap::autoscale(ColormapName::Viridis)));
        let cm = rig.colormapped()[0].colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 2.0));
    }

    #[test]
    fn colormapped_iso_colormap_re_resolves_on_data_change() {
        // Added before data (unresolved), then resolved once the field has data
        // and re-resolved when it changes (silx `_syncDataWithParent`).
        let mut rig = CRig::new(ComplexField3D::new());
        rig.add_colormapped(real_iso(Colormap::autoscale(ColormapName::Viridis)));
        let (re, im) = ramp_complex_3();
        let field = rig.field;
        rig.tree
            .item_mut::<ComplexField3D>(field)
            .unwrap()
            .set_data(&re, &im, 3, 3, 3);
        let cm = rig.colormapped()[0].colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 2.0));
        // Double every Real value (re *= 2) → Real range 0..4.
        let re2: Vec<f32> = re.iter().map(|&v| v * 2.0).collect();
        rig.tree
            .item_mut::<ComplexField3D>(field)
            .unwrap()
            .set_data(&re2, &im, 3, 3, 3);
        let cm = rig.colormapped()[0].colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 4.0));
    }

    #[test]
    fn colormapped_iso_pinned_colormap_survives_data() {
        // A pinned range is not touched by autoscale on set_data.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.add_colormapped(real_iso(Colormap::new(ColormapName::Viridis, -10.0, 10.0)));
        let cm = rig.colormapped()[0].colormap();
        assert_eq!((cm.vmin, cm.vmax), (-10.0, 10.0));
    }

    #[test]
    fn set_complex_mode_clears_colormapped_isosurfaces() {
        // silx clears every iso-surface on a mode change — colormapped included.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.add_colormapped(real_iso(Colormap::autoscale(ColormapName::Viridis)));
        assert_eq!(rig.colormapped().len(), 1);
        assert!(rig.set_mode(ComplexMode::Real));
        assert!(rig.colormapped().is_empty());
    }

    #[test]
    fn cut_plane_mode_defaults_to_none_and_round_trips() {
        let mut cp = ComplexCutPlane::new();
        assert_eq!(cp.complex_mode(), None);
        assert!(cp.set_complex_mode(Some(ComplexMode::Phase)));
        assert!(!cp.set_complex_mode(Some(ComplexMode::AmplitudePhase)));
        assert_eq!(cp.complex_mode(), Some(ComplexMode::Phase));
        assert!(cp.set_complex_mode(None));
        assert_eq!(cp.complex_mode(), None);
    }

    #[test]
    fn colormapped_iso_emits_a_lit_mesh_coloured_by_its_mode() {
        // The surface (Absolute crosses 1.5) is emitted as lit triangles whose
        // colours vary with the colour mode (Imaginary = x) along the surface.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.add_colormapped(ComplexIsosurface::new(
            1.5,
            ComplexMode::Imaginary,
            Colormap::autoscale(ColormapName::Viridis),
            Color32::from_rgba_unmultiplied(0, 0, 0, 128),
        ));
        let g = rig.geometry();
        assert!(
            !g.meshes.is_empty(),
            "colormapped iso-surface emits lit mesh triangles"
        );
        let colours: std::collections::HashSet<[u32; 4]> =
            g.meshes.iter().map(|v| v.color.map(f32::to_bits)).collect();
        assert!(
            colours.len() > 1,
            "a colormapped surface is not a single solid colour"
        );
    }

    #[test]
    fn hidden_colormapped_isosurface_emits_no_geometry() {
        // The node's visibility reaches the colormapped iso-surfaces too.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        let id = rig.add_colormapped(ComplexIsosurface::new(
            1.5,
            ComplexMode::Imaginary,
            Colormap::autoscale(ColormapName::Viridis),
            Color32::from_rgba_unmultiplied(0, 0, 0, 128),
        ));
        assert!(
            !rig.geometry().meshes.is_empty(),
            "visible surface emits triangles"
        );
        rig.tree.set_visible(id, false);
        assert!(
            rig.geometry().meshes.is_empty(),
            "hidden surface emits no geometry"
        );
    }

    #[test]
    fn cut_plane_with_its_own_mode_reslices_and_reranges() {
        // R2-49 branch 1: the cut plane can show a different projection than the
        // iso-surfaces. Overriding its mode changes the sliced texture; the same
        // mode as the field falls back to the field slice.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.tree.set_visible(rig.cut, true);
        rig.cut_mut()
            .cut_plane_mut()
            .set_point(Vec3::new(0.0, 1.5, 0.0));

        let g_default = rig.geometry();
        assert_eq!(g_default.textured_meshes.len(), 1, "field-mode slice");

        rig.cut_mut().set_complex_mode(Some(ComplexMode::Real));
        let g_real = rig.geometry();
        assert_eq!(g_real.textured_meshes.len(), 1);
        assert_ne!(
            g_default.textured_meshes[0].pixels, g_real.textured_meshes[0].pixels,
            "own-mode slice differs from the field-mode slice"
        );

        // Own mode == field mode (Absolute) short-circuits to the field slice.
        rig.cut_mut().set_complex_mode(Some(ComplexMode::Absolute));
        let g_same = rig.geometry();
        assert_eq!(
            g_same.textured_meshes[0].pixels, g_default.textured_meshes[0].pixels,
            "own mode equal to the field mode uses the field slice"
        );
    }

    #[test]
    fn cut_plane_with_its_own_mode_ranges_over_that_modes_data() {
        // silx `ComplexCutPlane._syncDataWithParent` takes `getDataRange(mode)`.
        let (re, im) = ramp_complex_3();
        let mut rig = CRig::new(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
        rig.cut_mut()
            .cut_plane_mut()
            .set_colormap(Colormap::autoscale(ColormapName::Viridis));
        rig.cut_mut().set_complex_mode(Some(ComplexMode::Real));
        let cm = rig.cut().cut_plane().colormap();
        assert_eq!((cm.vmin, cm.vmax), (0.0, 2.0), "Real = z ∈ [0, 2]");
    }
}

/// A clipping plane (silx `items/clipplane.py`): the items that follow it in
/// its group, and their descendants, are cut away on the negative side of the
/// plane; the plane's outline with the group's bounds is drawn, in the tree's
/// foreground colour (its highlight colour while selected). The plane is
/// in the frame of the group holding it, moved by the item's own transform
/// (silx's `ClipPlane` is an `Item3D` with none, so this goes beyond silx).
#[derive(Clone, Debug)]
pub struct ClipPlane {
    plane: Plane,
    stroke_visible: bool,
    transform: Item3DTransform,
}

impl ClipPlane {
    /// A plane through `point` with `normal`; a zero normal is no plane and
    /// clips nothing. The outline is white and visible, as silx's default.
    pub fn new(point: Vec3, normal: Vec3) -> Self {
        ClipPlane {
            plane: Plane::new(point, normal),
            stroke_visible: true,
            transform: Item3DTransform::default(),
        }
    }

    /// The plane (point and unit normal).
    pub fn plane(&self) -> &Plane {
        &self.plane
    }

    /// The plane as drawn, clipped and picked: [`plane`](Self::plane) moved by
    /// the item's transform, in the frame of the holding group.
    pub fn effective_plane(&self) -> Plane {
        if self.transform.is_identity() {
            return self.plane;
        }
        let m = self.transform.composed_matrix(None);
        Plane::new(
            m.transform_point(self.plane.point(), false),
            m.transform_normal(self.plane.normal()),
        )
    }

    /// Set a point of the plane.
    pub fn set_point(&mut self, point: Vec3) {
        self.plane.set_point(point);
    }

    /// Set the normal; it is normalised, a zero normal removes the plane.
    pub fn set_normal(&mut self, normal: Vec3) {
        self.plane.set_normal(normal);
    }

    /// Set the plane equation `a·x + b·y + c·z + d = 0`, normalised (silx
    /// `PlaneMixIn.setParameters`).
    pub fn set_parameters(&mut self, parameters: [f32; 4]) {
        self.plane.set_parameters(parameters);
    }

    /// Whether the plane outline is drawn (silx `setStrokeVisible`).
    pub fn set_stroke_visible(&mut self, visible: bool) {
        self.stroke_visible = visible;
    }

    /// Whether the plane outline is drawn.
    pub fn stroke_visible(&self) -> bool {
        self.stroke_visible
    }
}

impl SceneItem for ClipPlane {
    fn is_data_item(&self) -> bool {
        false
    }
    /// Draws nothing here: the tree draws the outline against its group's
    /// bounds and applies the clip to the siblings that follow.
    fn append_to(&self, _geometry: &mut Scene3dGeometry) {}
    fn raw_bounds(&self) -> Option<(Vec3, Vec3)> {
        None
    }
    fn transform(&self) -> &Item3DTransform {
        &self.transform
    }
    fn transform_mut(&mut self) -> &mut Item3DTransform {
        &mut self.transform
    }
    fn type_name(&self) -> &'static str {
        "ClipPlane"
    }
    fn as_clip_plane(&self) -> Option<&ClipPlane> {
        Some(self)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
