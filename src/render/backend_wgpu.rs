//! The wgpu backend — the `egui_wgpu::CallbackTrait` impl and persistent GPU
//! resources.
//!
//! Slice 1, step 1 scope: a "clear" pipeline that fills the data rect with a
//! solid color, plus the uniform holding that color. Image/curve pipelines and
//! per-plot/per-item GPU state maps are added to [`WgpuResources`] in later
//! steps (`doc/design.md` §3.1·§11).

use std::collections::HashMap;
use std::num::NonZeroU64;

use egui::{Color32, Pos2, Rect};
use egui_wgpu::{RenderState, wgpu};

use crate::core::backend::{
    Backend, CurveColor, CurveSpec, ImagePixelsSpec, ImageSpec, ItemHandle, MarkerSpec, PickResult,
    ShapeSpec, TriangleSpec,
};
use crate::core::curve_pick::CurvePickData;
use crate::core::marker::Marker;
use crate::core::plot::{Plot, PlotId};
use crate::core::shape::{DrawSeq, Shape, ShapeKind};
use crate::core::transform::{
    KeepDim, Margins, OrthoMatrix, Scale, Transform, YAxis, clamp_axis_limits,
};
use crate::core::triangles::Triangles;
use crate::image_index;
use crate::render::gpu_curve::{CurveData, CurvePipeline, GpuCurve, gpu_color};
use crate::render::gpu_image::{
    AggregationMode, GpuImage, ImageData, ImagePipeline, ImagePixels, aggregate_blocks,
    colormap_for_rendering, level_of_detail,
};

const OVERLAY_PICK_TOLERANCE_PX: f32 = 5.0;

/// Per-plot GPU data: the color uniform + bind group for the clear pass, and
/// the image/curve GPU buffers. Keyed by [`PlotId`] in [`WgpuResources`].
pub(crate) struct PlotGpuData {
    color_uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    images: Vec<GpuImage>,
    curves: Vec<GpuCurve>,
    /// Draw order over `images` and `curves` (silx stacks every base item in
    /// one z-ordered list). Rebuilt to "images, then curves" whenever either
    /// set is replaced; `set_draw_order` interleaves them afterwards.
    order: Vec<GpuSlot>,
}

/// One entry of a plot's GPU draw order: an index into `images` or `curves`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuSlot {
    Image(usize),
    Curve(usize),
}

impl PlotGpuData {
    fn reset_order(&mut self) {
        self.order = (0..self.images.len())
            .map(GpuSlot::Image)
            .chain((0..self.curves.len()).map(GpuSlot::Curve))
            .collect();
    }

    /// The slots of `range`, clamped to the order's length.
    fn slots(&self, range: &std::ops::Range<usize>) -> &[GpuSlot] {
        let end = range.end.min(self.order.len());
        self.order.get(range.start.min(end)..end).unwrap_or(&[])
    }
}

/// GPU resources that persist across frames. Stored as a single type in
/// `egui_wgpu`'s `callback_resources` (a type map).
///
/// Per-plot state is keyed by [`PlotId`] in `plots`, so multiple independent
/// plots can coexist in the same egui app without sharing GPU buffers.
pub struct WgpuResources {
    clear_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    image_pipeline: ImagePipeline,
    curve_pipeline: CurvePipeline,
    /// Per-plot GPU data, keyed by plot ID.
    plots: HashMap<PlotId, PlotGpuData>,
    /// Whether the render target is an sRGB format; see [`Self::encode_color`].
    srgb_target: bool,
}

impl WgpuResources {
    /// Build the clear pipeline and shared bind group layout. Per-plot state is
    /// allocated lazily by `WgpuResources::get_or_insert_plot`.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot clear"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/clear.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rsplot clear bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rsplot clear layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let clear_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot clear pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                // blend: None (from target_format.into()) → replace write = a true clear.
                targets: &[Some(target_format.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let image_pipeline = ImagePipeline::new(device, target_format);
        let curve_pipeline = CurvePipeline::new(device, target_format);

        Self {
            clear_pipeline,
            bind_group_layout,
            image_pipeline,
            curve_pipeline,
            plots: HashMap::new(),
            srgb_target: target_format.is_srgb(),
        }
    }

    /// Encode a colour the way the clear pass must write it to the render
    /// target (the same rule the curves use; see
    /// [`gpu_color`](crate::render::gpu_curve::gpu_color)).
    pub(crate) fn encode_color(&self, color: Color32) -> [f32; 4] {
        gpu_color(color, self.srgb_target)
    }

    /// Return the [`PlotGpuData`] for `plot_id`, inserting a fresh entry if it
    /// does not yet exist.
    pub(crate) fn get_or_insert_plot(
        &mut self,
        device: &wgpu::Device,
        plot_id: PlotId,
    ) -> &mut PlotGpuData {
        if !self.plots.contains_key(&plot_id) {
            let color_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rsplot clear color"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rsplot clear bg"),
                layout: &self.bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: color_uniform.as_entire_binding(),
                }],
            });
            self.plots.insert(
                plot_id,
                PlotGpuData {
                    color_uniform,
                    bind_group,
                    images: Vec::new(),
                    curves: Vec::new(),
                    order: Vec::new(),
                },
            );
        }
        self.plots.get_mut(&plot_id).unwrap()
    }

    /// Render the data layer (background clear, image, curves) for the given
    /// per-axis transforms into an offscreen `size = (w, h)` texture, read it
    /// back, and return tightly packed RGBA8 pixels (top row first). Used by
    /// [`crate::render::save::save_graph`] (`doc/design.md` §13 E1).
    ///
    /// `bg` is the clear color as [`Self::encode_color`] encodes it for
    /// `target_format`; the orthos/axis_scale pairs
    /// are the same matrices the on-screen [`CurveCallback`] uses for each Y
    /// axis. Curves are drawn at whatever resolution they were last decimated
    /// to, and dashed lines reuse the dash arc length last computed for the
    /// on-screen view; neither is recomputed here, so a save target whose size
    /// differs from the on-screen data area keeps the on-screen dash metric.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_to_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        plot_id: PlotId,
        size: (u32, u32),
        bg: [f32; 4],
        ortho_left: OrthoMatrix,
        axis_scale_left: [Scale; 2],
        ortho_right: OrthoMatrix,
        axis_scale_right: [Scale; 2],
        ortho_extra: &[OrthoMatrix],
        axis_scale_extra: &[[Scale; 2]],
    ) -> Result<Vec<u8>, crate::render::save::SaveError> {
        use crate::core::transform::YAxis;
        use crate::render::save::{padded_bytes_per_row, rows_to_rgba8};

        let no_data = || crate::render::save::SaveError::Readback("no GPU data for plot_id".into());
        let plot_data = self.plots.get_mut(&plot_id).ok_or_else(no_data)?;

        let (w, h) = size;
        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rsplot offscreen target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        // Stamp the offscreen uniforms (line width uses the target pixel size).
        let viewport_px = [w as f32, h as f32];
        for image in &plot_data.images {
            image.write_uniforms(queue, ortho_left, axis_scale_left);
        }
        for curve in &mut plot_data.curves {
            let (ortho, axis_scale) = match curve.y_axis {
                YAxis::Left => (ortho_left, axis_scale_left),
                YAxis::Right => (ortho_right, axis_scale_right),
                // An extra axis with no built matrix (unknown index / no range)
                // falls back to the left axis, matching the on-screen path.
                YAxis::Extra(n) => match (ortho_extra.get(n), axis_scale_extra.get(n)) {
                    (Some(&o), Some(&l)) => (o, l),
                    _ => (ortho_left, axis_scale_left),
                },
            };
            curve.sync_axis_scale(queue, axis_scale);
            curve.write_uniforms(queue, ortho, viewport_px, 1.0);
        }
        let plot_data = self.plots.get(&plot_id).ok_or_else(no_data)?;

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rsplot offscreen pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: bg[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // The render pass viewport defaults to the full target; curves
            // draw in order, as on screen.
            for slot in &plot_data.order {
                match *slot {
                    GpuSlot::Image(i) => plot_data.images[i].draw(&mut rp, &self.image_pipeline),
                    GpuSlot::Curve(i) => {
                        draw_curve_unit(&plot_data.curves[i], &mut rp, &self.curve_pipeline)
                    }
                }
            }
        }

        // Copy the target into a readback buffer with a padded row stride.
        let bpr = padded_bytes_per_row(w);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot readback"),
            size: (bpr as u64) * (h as u64),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            extent,
        );
        queue.submit([encoder.finish()]);

        // Map the buffer and block until the GPU is done.
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| crate::render::save::SaveError::Readback(format!("poll: {e}")))?;
        rx.recv()
            .map_err(|e| crate::render::save::SaveError::Readback(format!("map channel: {e}")))?
            .map_err(|e| crate::render::save::SaveError::Readback(format!("buffer map: {e}")))?;

        let rgba = {
            let mapped = buffer.slice(..).get_mapped_range().map_err(|e| {
                crate::render::save::SaveError::Readback(format!("buffer map: {e}"))
            })?;
            rows_to_rgba8(&mapped, w, h, bpr, target_format)
        };
        buffer.unmap();
        Ok(rgba)
    }
}

#[derive(Clone, Debug)]
enum BackendItem {
    Curve {
        handle: ItemHandle,
        data: CurveData,
    },
    Image {
        handle: ItemHandle,
        data: AggregatedImage,
    },
    Triangles {
        handle: ItemHandle,
        data: Triangles,
    },
    Shape {
        handle: ItemHandle,
        data: Shape,
    },
    Marker {
        handle: ItemHandle,
        data: Marker,
    },
}

/// An image and how it is reduced to screen resolution (silx
/// `ImageDataAggregated`): `source` is the full-resolution image; what is
/// uploaded is [`displayed`](Self::displayed) at the plot's level of detail.
#[derive(Clone, Debug)]
struct AggregatedImage {
    source: ImageData,
    aggregation: AggregationMode,
    /// The level of detail last uploaded.
    lod: std::cell::Cell<(u32, u32)>,
    /// Aggregated images by level of detail (silx `__cacheLODData`); the item is
    /// rebuilt when its data or mode changes, which drops it.
    cache: std::cell::RefCell<HashMap<(u32, u32), ImageData>>,
}

impl AggregatedImage {
    fn new(source: ImageData, aggregation: AggregationMode) -> Self {
        Self {
            source,
            aggregation,
            lod: std::cell::Cell::new((1, 1)),
            cache: std::cell::RefCell::new(HashMap::new()),
        }
    }

    /// Whether the level of detail applies: a scalar image with a mode set.
    fn is_aggregated(&self) -> bool {
        self.aggregation != AggregationMode::None
            && matches!(self.source.pixels, ImagePixels::Scalar { .. })
    }

    /// The image to upload at `lod` (silx `_addBackendRenderer`): the blocks
    /// reduced with the mode, the scale grown by the block so the image covers
    /// the same extent. A block larger than the image is cut to it.
    fn displayed(&self, lod: (u32, u32)) -> ImageData {
        let ImagePixels::Scalar { data, colormap } = &self.source.pixels else {
            return self.source.clone();
        };
        if !self.is_aggregated() {
            return self.source.clone();
        }
        let (w, h) = (self.source.width, self.source.height);
        let lod = (lod.0.clamp(1, w.max(1)), lod.1.clamp(1, h.max(1)));
        if let Some(image) = self.cache.borrow().get(&lod) {
            return image.clone();
        }
        let (agg, agg_w, agg_h) = aggregate_blocks(data, w, h, lod.0, lod.1, self.aggregation);
        // A per-pixel alpha map is reduced by the same blocks (mean coverage).
        let alpha_map = self
            .source
            .alpha_map
            .as_ref()
            .map(|am| aggregate_blocks(am, w, h, lod.0, lod.1, AggregationMode::Mean).0);
        let mut image = ImageData::new(agg_w, agg_h, agg, (**colormap).clone());
        image.alpha_map = alpha_map;
        image.origin = self.source.origin;
        image.scale = (
            self.source.scale.0 * f64::from(lod.0),
            self.source.scale.1 * f64::from(lod.1),
        );
        image.alpha = self.source.alpha;
        image.interpolation = self.source.interpolation;
        self.cache.borrow_mut().insert(lod, image.clone());
        image
    }
}

impl BackendItem {
    fn handle(&self) -> ItemHandle {
        match self {
            BackendItem::Curve { handle, .. }
            | BackendItem::Image { handle, .. }
            | BackendItem::Triangles { handle, .. }
            | BackendItem::Shape { handle, .. }
            | BackendItem::Marker { handle, .. } => *handle,
        }
    }

    /// A curve on the right axis: drawing or undrawing one is what sets silx's
    /// `isY2Axis` (BackendOpenGL.py:1068-1069, 1240).
    fn is_right_curve(&self) -> bool {
        matches!(self, BackendItem::Curve { data, .. } if data.y_axis == YAxis::Right)
    }

    /// An item silx counts on the right axis when a right curve is undrawn:
    /// an `items.YAxisMixIn` item, a curve or a marker here
    /// (BackendOpenGL.py:1241-1246).
    fn is_on_right_axis(&self) -> bool {
        match self {
            BackendItem::Curve { data, .. } => data.y_axis == YAxis::Right,
            BackendItem::Marker { data, .. } => data.y_axis == YAxis::Right,
            _ => false,
        }
    }
}

/// silx `Curve._DEFAULT_Z_LAYER` (also histograms and scatters); images,
/// shapes and markers default to 0.
const CURVE_DEFAULT_Z: f32 = 1.0;
/// silx `addShape` default layer.
const SHAPE_DEFAULT_Z: f32 = 2.0;

/// Retained wgpu implementation of the backend-facing API.
///
/// The struct owns the plot model plus the backend item registry. GPU data
/// items (`add_curve`/`add_image`) are synchronized into [`WgpuResources`];
/// overlay items (`add_triangles`/`add_shape`/`add_marker`) are mirrored onto
/// [`Plot`] so [`crate::PlotView`] draws them each frame.
pub struct WgpuBackend {
    render_state: RenderState,
    plot: Plot,
    next_handle: ItemHandle,
    items: Vec<BackendItem>,
    last_data_area: Option<Rect>,
    /// The image whose colormap the colorbar shows (silx: the active image).
    colorbar_item: Option<ItemHandle>,
    /// The colorbar has been driven by an active-image change at least once
    /// (silx `ColorBarWidget` connected to the plot).
    colorbar_engaged: bool,
    /// The colormap the bar shows while no image is active: the active
    /// scatter's, or the plot default (silx `_syncWithDefaultColormap`).
    colorbar_default: Option<crate::core::colormap::Colormap>,
    /// Visibility state per item. Default `true`. Invisible items are excluded
    /// from every draw pass and from overlay lists, but their handles remain live.
    item_visible: HashMap<ItemHandle, bool>,
    /// Draw-order z-value per item. Default `0.0`. Within each GPU item type
    /// (images, curves), items are sorted ascending by z before drawing.
    item_z: HashMap<ItemHandle, f32>,
    /// Insertion-order stamp per item, from the plot's one counter, so GPU
    /// items stack against the plot's shapes and lines by insertion order.
    item_seq: HashMap<ItemHandle, DrawSeq>,
    /// Set when an item mutation invalidated the GPU curve/image set;
    /// [`flush_scene`](Self::flush_scene) rebuilds once per frame. Deferring
    /// the rebuild is what makes a batch of mutations (clearing and re-adding
    /// N curves, re-ordering every z) cost one scene sync instead of one *per
    /// mutation* — the per-mutation sync made every rebuild O(N²) in GPU
    /// buffer creation. `Cell` so the `&self` save path can flush too.
    scene_dirty: std::cell::Cell<bool>,
}

impl WgpuBackend {
    /// Install wgpu resources and create an empty backend for `plot_id`.
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        Self::from_plot(render_state, Plot::new(plot_id))
    }

    /// Install wgpu resources and attach an existing plot model.
    pub fn from_plot(render_state: &RenderState, plot: Plot) -> Self {
        install(render_state);
        Self {
            render_state: render_state.clone(),
            plot,
            next_handle: 1,
            items: Vec::new(),
            last_data_area: None,
            colorbar_item: None,
            colorbar_engaged: false,
            colorbar_default: None,
            item_visible: HashMap::new(),
            item_z: HashMap::new(),
            item_seq: HashMap::new(),
            scene_dirty: std::cell::Cell::new(false),
        }
    }

    /// Rebuild the GPU curve/image set if any mutation invalidated it since the
    /// last flush. Called once per frame by the widget before drawing, and by
    /// the save paths before reading pixels back; a no-op when nothing changed.
    pub fn flush_scene(&self) {
        let dirty = self.scene_dirty.replace(false);
        if dirty || self.level_of_detail_changed() {
            self.sync_gpu_items();
        }
    }

    /// The level of detail `image` is displayed at (silx `_getLevelOfDetails`):
    /// from the size of a screen pixel in data units, `(1, 1)` without a plot
    /// area or on a non-linear axis.
    fn level_of_detail_of(&self, image: &AggregatedImage) -> (u32, u32) {
        let Some(area) = self.last_data_area else {
            return (1, 1);
        };
        if self.plot.x_scale != Scale::Linear
            || self.plot.y_scale != Scale::Linear
            || area.width() <= 0.0
            || area.height() <= 0.0
        {
            return (1, 1);
        }
        let (xmin, xmax, ymin, ymax) = self.plot.limits;
        let pixel = (
            (xmax - xmin).abs() / f64::from(area.width()),
            (ymax - ymin).abs() / f64::from(area.height()),
        );
        level_of_detail(pixel, image.source.scale)
    }

    /// Whether an aggregated image shown is displayed at a stale level of detail.
    fn level_of_detail_changed(&self) -> bool {
        self.visible_items_sorted_by_z().iter().any(|item| {
            matches!(item, BackendItem::Image { data, .. }
                if data.is_aggregated() && data.lod.get() != self.level_of_detail_of(data))
        })
    }

    /// The size in pixels of the image `handle` as uploaded: its data size, or
    /// the aggregated size at the current level of detail.
    pub fn image_displayed_size(&self, handle: ItemHandle) -> Option<(u32, u32)> {
        match self.find_item(handle)? {
            BackendItem::Image { data, .. } => {
                let image = data.displayed(data.lod.get());
                Some((image.width, image.height))
            }
            _ => None,
        }
    }

    /// The plot model to pass to [`crate::PlotView`].
    pub fn plot(&self) -> &Plot {
        &self.plot
    }

    /// Mutable plot model to pass to [`crate::PlotView`].
    pub fn plot_mut(&mut self) -> &mut Plot {
        &mut self.plot
    }

    /// Choose what the colorbar shows: the colormap of `item` (an image) or,
    /// with no image, `fallback` (the active scatter's or the plot default's
    /// colormap). Neither gives an empty bar (silx `setColormap(None)`).
    pub fn set_colorbar_source(
        &mut self,
        item: Option<ItemHandle>,
        fallback: Option<crate::core::colormap::Colormap>,
    ) {
        self.colorbar_engaged = true;
        self.colorbar_item = item;
        self.colorbar_default = fallback;
        self.sync_plot_items();
    }

    /// Record the data-area rect returned by the widget's transform. This
    /// enables [`Backend::data_to_pixel`], [`Backend::pixel_to_data`], and
    /// [`Backend::plot_bounds_in_pixels`] between frames.
    pub fn set_plot_bounds_in_pixels(&mut self, data_area: Rect) {
        self.last_data_area = Some(data_area);
    }

    /// Allocate a handle with silx's default z for the item kind (`z` is 1 for
    /// curves, histograms and scatters, 2 for shapes, 0 for everything else) and stamp its
    /// insertion order.
    fn alloc_handle(&mut self, z: f32) -> ItemHandle {
        let handle = self.next_handle;
        self.next_handle = self
            .next_handle
            .checked_add(1)
            .expect("backend item handle overflow");
        self.item_visible.insert(handle, true);
        self.item_z.insert(handle, z);
        let seq = self.plot.next_draw_seq();
        self.item_seq.insert(handle, seq);
        handle
    }

    /// Show or hide an item. Hidden items are excluded from all draw passes.
    /// Returns `false` if the handle is unknown.
    pub fn set_item_visible(&mut self, handle: ItemHandle, visible: bool) -> bool {
        let Some(v) = self.item_visible.get_mut(&handle) else {
            return false;
        };
        if *v == visible {
            return true;
        }
        *v = visible;
        if self
            .find_item(handle)
            .is_some_and(BackendItem::is_right_curve)
        {
            self.refresh_right_axis();
        }
        self.sync_plot_items();
        self.scene_dirty.set(true);
        true
    }

    /// Whether an item is currently visible. Returns `true` for unknown handles
    /// (conservative default so callers can always draw safely).
    pub fn is_item_visible(&self, handle: ItemHandle) -> bool {
        self.item_visible.get(&handle).copied().unwrap_or(true)
    }

    /// Set the draw-order z-value for an item. Items with a higher z are drawn
    /// on top of items with a lower z, whatever their kind; equal z stack by
    /// insertion order (silx `getItemsFromBackToFront`).
    /// Returns `false` if the handle is unknown.
    pub fn set_item_z(&mut self, handle: ItemHandle, z: f32) -> bool {
        let Some(v) = self.item_z.get_mut(&handle) else {
            return false;
        };
        if *v == z {
            return true;
        }
        *v = z;
        self.sync_plot_items();
        self.scene_dirty.set(true);
        true
    }

    /// The item's stacking key: its z, then its insertion order.
    fn stack_key(&self, handle: ItemHandle) -> DrawSeq {
        let z = self.item_z.get(&handle).copied().unwrap_or(0.0);
        self.item_seq
            .get(&handle)
            .copied()
            .unwrap_or_default()
            .with_z(z)
    }

    /// Current z-value for an item. Returns `0.0` for unknown handles.
    pub fn item_z(&self, handle: ItemHandle) -> f32 {
        self.item_z.get(&handle).copied().unwrap_or(0.0)
    }

    fn visible_items_sorted_by_z(&self) -> Vec<&BackendItem> {
        let mut items: Vec<(DrawSeq, &BackendItem)> = self
            .items
            .iter()
            .filter(|item| {
                self.item_visible
                    .get(&item.handle())
                    .copied()
                    .unwrap_or(true)
            })
            .map(|item| (self.stack_key(item.handle()), item))
            .collect();
        items.sort_by(|a, b| a.0.cmp_stack(b.0));
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn sync_gpu_items(&self) {
        let visible = self.visible_items_sorted_by_z();
        let images: Vec<ImageData> = visible
            .iter()
            .filter_map(|item| match item {
                BackendItem::Image { data, .. } => {
                    let lod = self.level_of_detail_of(data);
                    data.lod.set(lod);
                    Some(data.displayed(lod))
                }
                _ => None,
            })
            .collect();
        let curves: Vec<CurveData> = visible
            .iter()
            .filter_map(|item| match item {
                BackendItem::Curve { data, .. } => Some(data.clone()),
                _ => None,
            })
            .collect();
        let (mut next_image, mut next_curve) = (0, 0);
        let order: Vec<GpuSlot> = visible
            .iter()
            .filter_map(|item| match item {
                BackendItem::Image { .. } => {
                    next_image += 1;
                    Some(GpuSlot::Image(next_image - 1))
                }
                BackendItem::Curve { .. } => {
                    next_curve += 1;
                    Some(GpuSlot::Curve(next_curve - 1))
                }
                _ => None,
            })
            .collect();
        set_images(&self.render_state, self.plot.id, &images);
        set_curves(&self.render_state, self.plot.id, &curves);
        set_draw_order(&self.render_state, self.plot.id, &order);
    }

    /// silx `BackendOpenGL` `_plotFrame.isY2Axis`, set each time a curve on the
    /// right axis is drawn or undrawn (`addCurve` and `remove`,
    /// BackendOpenGL.py:1068-1069, 1238-1247): whether an item of the plot,
    /// hidden or not, curve or marker, is on the right axis. Hiding the only
    /// right curve thus keeps the axis, and adding or removing a marker or a
    /// hidden curve leaves it as it is. A host that keeps its own items answers
    /// for them through [`Self::remove_hosted`].
    fn refresh_right_axis(&mut self) {
        let on = self.right_items();
        self.plot.set_right_axis(on);
    }

    /// Whether an item, hidden or not, is on the right axis.
    fn right_items(&self) -> bool {
        self.items.iter().any(BackendItem::is_on_right_axis)
    }

    fn sync_plot_items(&mut self) {
        // Collect cloned overlay data first so there is no outstanding borrow on
        // `self` when `self.plot.*` fields are assigned below.
        let mut triangles: Vec<Triangles> = Vec::new();
        let mut shapes: Vec<Shape> = Vec::new();
        let mut markers: Vec<Marker> = Vec::new();
        // Parallel to `markers`: marker_handles[i] is the handle of markers[i],
        // pushed in lockstep below so the mirror index maps back to the backend
        // item for drag persistence.
        let mut marker_handles: Vec<ItemHandle> = Vec::new();
        let mut colormap = None;

        let visible = self.visible_items_sorted_by_z();
        let mut triangle_stack: Vec<DrawSeq> = Vec::new();
        let mut gpu_stack: Vec<DrawSeq> = Vec::new();
        for item in &visible {
            let key = self.stack_key(item.handle());
            match item {
                BackendItem::Triangles { data, .. } => {
                    triangles.push(data.clone());
                    triangle_stack.push(key);
                }
                BackendItem::Shape { data, .. } => {
                    let mut data = data.clone();
                    data.seq.set_z(key.z());
                    shapes.push(data);
                }
                BackendItem::Marker { handle, data } => {
                    let mut data = data.clone();
                    data.seq.set_z(key.z());
                    markers.push(data);
                    marker_handles.push(*handle);
                }
                BackendItem::Image { .. } | BackendItem::Curve { .. } => gpu_stack.push(key),
            }
        }
        // silx `ColorBarWidget._activeImageChanged`: the colorbar shows the
        // active image's colormap (none for an RGBA image), hidden or not.
        if let Some(handle) = self.colorbar_item
            && let Some(BackendItem::Image { data, .. }) = self.find_item(handle)
        {
            colormap = data.source.colormap().cloned();
        } else if self.colorbar_item.is_none() {
            colormap = self.colorbar_default.clone();
        }

        self.plot.triangles = triangles;
        self.plot.triangle_stack = triangle_stack;
        self.plot.gpu_stack = gpu_stack;
        self.plot
            .set_overlay_mirror(shapes, markers, marker_handles);
        self.plot.colorbar_empty = self.colorbar_engaged && colormap.is_none();
        self.plot.colormap = colormap;
    }

    fn transform_for(&self, axis: YAxis) -> Option<Transform> {
        let area = self.last_data_area?;
        match axis {
            YAxis::Left => Some(self.plot.transform(area)),
            YAxis::Right => Some(self.plot.transform_y2(area)),
            YAxis::Extra(n) => self.plot.transform_extra(n, area),
        }
    }

    fn find_item(&self, handle: ItemHandle) -> Option<&BackendItem> {
        self.items.iter().find(|item| item.handle() == handle)
    }

    /// The curve as drawn, with the active-curve style applied.
    #[cfg(test)]
    pub(crate) fn drawn_curve(&self, handle: ItemHandle) -> Option<&CurveData> {
        match self.find_item(handle)? {
            BackendItem::Curve { data, .. } => Some(data),
            _ => None,
        }
    }

    /// Replace the data/style for an existing curve handle.
    pub fn update_curve(&mut self, handle: ItemHandle, curve: CurveSpec<'_>) -> bool {
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| matches!(item, BackendItem::Curve { handle: h, .. } if *h == handle))
        else {
            return false;
        };
        let was_right = item.is_right_curve();
        *item = BackendItem::Curve {
            handle,
            data: curve_data_from_spec(curve),
        };
        let is_right = item.is_right_curve();
        if (was_right || is_right) && self.is_item_visible(handle) {
            self.refresh_right_axis();
        }
        self.scene_dirty.set(true);
        true
    }

    /// Replace the data/style for an existing image handle.
    pub fn update_image(&mut self, handle: ItemHandle, image: ImageSpec<'_>) -> bool {
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| matches!(item, BackendItem::Image { handle: h, .. } if *h == handle))
        else {
            return false;
        };
        *item = BackendItem::Image {
            handle,
            data: image_from_spec(image),
        };
        self.sync_plot_items();
        self.scene_dirty.set(true);
        true
    }

    /// Replace the [`Marker`] data for an existing marker handle, returning
    /// `false` if no marker with that handle exists.
    ///
    /// Markers are the per-frame mirror `plot.markers` (rebuilt from the backend
    /// items on every sync), so a live drag that mutates the mirror does not
    /// persist on its own — the next sync clobbers it. This writes the new data
    /// back to the owning `BackendItem::Marker` so subsequent syncs stay
    /// consistent. Markers are painter-drawn from `plot.markers`, not part of the
    /// GPU item set, so only `sync_plot_items` is needed (no `sync_gpu_items`).
    pub fn update_marker(&mut self, handle: ItemHandle, mut marker: Marker) -> bool {
        marker.seq = self.stack_key(handle);
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| matches!(item, BackendItem::Marker { handle: h, .. } if *h == handle))
        else {
            return false;
        };
        *item = BackendItem::Marker {
            handle,
            data: marker,
        };
        self.sync_plot_items();
        true
    }

    /// The [`Marker`] data of an existing marker handle (the persisted backend
    /// item, the source of truth), or `None` if no marker with that handle
    /// exists. Reads the backend item rather than the per-frame `plot.markers`
    /// mirror so it is correct even between syncs.
    pub fn marker(&self, handle: ItemHandle) -> Option<&Marker> {
        match self.find_item(handle) {
            Some(BackendItem::Marker { data, .. }) => Some(data),
            _ => None,
        }
    }

    /// Remove every backend item and synchronize GPU/plot state.
    pub fn clear_items(&mut self) {
        let undraws_right = self
            .items
            .iter()
            .any(|item| item.is_right_curve() && self.is_item_visible(item.handle()));
        self.items.clear();
        if undraws_right {
            self.refresh_right_axis();
        }
        self.item_visible.clear();
        self.item_z.clear();
        self.item_seq.clear();
        self.sync_plot_items();
        self.scene_dirty.set(true);
    }

    /// [`Backend::remove`] for a host that keeps its own items and removes the
    /// hidden ones from the backend, as silx's `PlotWidget` does: when `item` is
    /// a drawn right curve, `right_items` answers from the host's items, `item`
    /// gone and hidden ones included, whether one is on the right axis
    /// (BackendOpenGL.py:1241-1247); see `Self::refresh_right_axis`.
    pub fn remove_hosted(&mut self, item: ItemHandle, right_items: impl FnOnce() -> bool) -> bool {
        self.remove_with(item, |_| right_items())
    }

    fn remove_with(&mut self, item: ItemHandle, right_items: impl FnOnce(&Self) -> bool) -> bool {
        let undraws_right = self
            .find_item(item)
            .is_some_and(BackendItem::is_right_curve)
            && self.is_item_visible(item);
        let before = self.items.len();
        self.items.retain(|existing| existing.handle() != item);
        let removed = self.items.len() != before;
        if removed {
            self.item_visible.remove(&item);
            self.item_z.remove(&item);
            self.item_seq.remove(&item);
            if undraws_right {
                let on = right_items(self);
                self.plot.set_right_axis(on);
            }
            self.sync_plot_items();
            self.scene_dirty.set(true);
        }
        removed
    }
}

impl Backend for WgpuBackend {
    type SaveError = crate::render::save::SaveError;

    fn add_curve(&mut self, curve: CurveSpec<'_>) -> ItemHandle {
        let handle = self.alloc_handle(CURVE_DEFAULT_Z);
        let item = BackendItem::Curve {
            handle,
            data: curve_data_from_spec(curve),
        };
        let is_right = item.is_right_curve();
        self.items.push(item);
        if is_right {
            self.refresh_right_axis();
        }
        self.sync_plot_items();
        self.scene_dirty.set(true);
        handle
    }

    fn add_image(&mut self, image: ImageSpec<'_>) -> ItemHandle {
        let handle = self.alloc_handle(0.0);
        self.items.push(BackendItem::Image {
            handle,
            data: image_from_spec(image),
        });
        self.sync_plot_items();
        self.scene_dirty.set(true);
        handle
    }

    fn add_triangles(&mut self, tris: TriangleSpec<'_>) -> ItemHandle {
        let handle = self.alloc_handle(0.0);
        self.items.push(BackendItem::Triangles {
            handle,
            data: triangles_from_spec(tris),
        });
        self.sync_plot_items();
        handle
    }

    fn add_shape(&mut self, shape: ShapeSpec<'_>) -> ItemHandle {
        let handle = self.alloc_handle(SHAPE_DEFAULT_Z);
        let mut data = shape_from_spec(shape);
        data.seq = self.stack_key(handle);
        self.items.push(BackendItem::Shape { handle, data });
        self.sync_plot_items();
        handle
    }

    fn add_marker(&mut self, marker: MarkerSpec<'_>) -> ItemHandle {
        let handle = self.alloc_handle(0.0);
        let mut data = marker_from_spec(marker);
        // silx `_addMarker` constrains the initial position too.
        let (x, y) = data.position();
        data.set_position(x, y);
        data.seq = self.stack_key(handle);
        self.items.push(BackendItem::Marker { handle, data });
        self.sync_plot_items();
        handle
    }

    fn remove(&mut self, item: ItemHandle) -> bool {
        self.remove_with(item, Self::right_items)
    }

    fn set_limits(
        &mut self,
        xmin: f64,
        xmax: f64,
        ymin: f64,
        ymax: f64,
        y2: Option<(f64, f64)>,
        keep: Option<KeepDim>,
    ) {
        let x_log = self.plot.x_scale == Scale::Log10;
        let y_log = self.plot.y_scale == Scale::Log10;
        let (xmin, xmax) = clamp_axis_limits(xmin, xmax, x_log);
        let (ymin, ymax) = clamp_axis_limits(ymin, ymax, y_log);
        // silx scales the right axis with the left Y log state (`setLimits`
        // takes `getYAxis(axis="right")`, whose `_isLogarithmic` tracks left).
        let y2 = y2.map_or(self.plot.y2, |(lo, hi)| clamp_axis_limits(lo, hi, y_log));
        self.plot.set_view((xmin, xmax, ymin, ymax), y2, keep);
    }

    fn x_limits(&self) -> (f64, f64) {
        (self.plot.limits.0, self.plot.limits.1)
    }

    fn y_limits(&self, axis: YAxis) -> Option<(f64, f64)> {
        match axis {
            YAxis::Left => Some((self.plot.limits.2, self.plot.limits.3)),
            YAxis::Right => Some(self.plot.y2),
            YAxis::Extra(n) => self.plot.extra.get(n).and_then(|a| a.range),
        }
    }

    fn set_x_scale(&mut self, scale: Scale) {
        self.plot.x_scale = scale;
    }

    fn set_y_scale(&mut self, scale: Scale) {
        self.plot.y_scale = scale;
    }

    fn set_x_inverted(&mut self, on: bool) {
        self.plot.x_inverted = on;
    }

    fn set_y_inverted(&mut self, on: bool) {
        self.plot.y_inverted = on;
    }

    fn set_keep_data_aspect_ratio(&mut self, on: bool) {
        self.plot.keep_aspect = on;
        self.plot.refit_aspect();
    }

    fn data_to_pixel(&self, x: f64, y: f64, axis: YAxis) -> Option<Pos2> {
        self.transform_for(axis).map(|t| t.data_to_pixel(x, y))
    }

    fn pixel_to_data(&self, p: Pos2, axis: YAxis) -> Option<(f64, f64)> {
        self.transform_for(axis).map(|t| t.pixel_to_data(p))
    }

    fn plot_bounds_in_pixels(&self) -> Option<Rect> {
        self.last_data_area
    }

    fn set_axes_margins(&mut self, margins: Margins) {
        self.plot.margins = margins;
    }

    fn set_title(&mut self, title: Option<&str>) {
        self.plot.title = title.map(ToOwned::to_owned);
    }

    fn set_x_label(&mut self, label: Option<&str>) {
        self.plot.x_label = label.map(ToOwned::to_owned);
    }

    fn set_y_label(&mut self, label: Option<&str>, axis: YAxis) {
        match axis {
            YAxis::Left => self.plot.y_label = label.map(ToOwned::to_owned),
            YAxis::Right => self.plot.y2_label = label.map(ToOwned::to_owned),
            YAxis::Extra(n) => {
                if let Some(a) = self.plot.extra.get_mut(n) {
                    a.label = label.map(ToOwned::to_owned);
                }
            }
        }
    }

    fn set_foreground_colors(&mut self, foreground: Color32, grid: Color32) {
        self.plot.foreground = foreground;
        self.plot.grid_color = Some(grid);
    }

    fn set_background_colors(&mut self, background: Color32, data_background: Color32) {
        self.plot.background = background;
        self.plot.data_background = data_background;
    }

    fn pick_item(&self, p: Pos2, item: ItemHandle) -> Option<PickResult> {
        // silx `pickItem` picks nothing from outside the data area
        // (BackendOpenGL.py:1362-1367).
        if !self.last_data_area?.contains(p) {
            return None;
        }
        match self.find_item(item)? {
            BackendItem::Curve { data, .. } => {
                let transform = self
                    .transform_for(data.y_axis)
                    .or_else(|| self.transform_for(YAxis::Left))?;
                pick_curve(data, &transform, p)
            }
            BackendItem::Image { data, .. } => {
                let transform = self.transform_for(YAxis::Left)?;
                pick_image_pixel(&data.source, &transform, p)
                    .map(|(col, row)| PickResult::ImagePixel { col, row })
            }
            BackendItem::Triangles { handle, data } => {
                let transform = self.transform_for(YAxis::Left)?;
                let points = pick_triangles(data, &transform, p);
                (!points.is_empty()).then_some(PickResult::TrianglePoints {
                    handle: *handle,
                    points,
                })
            }
            BackendItem::Shape { handle, data } => {
                let transform = self.transform_for(YAxis::Left)?;
                pick_shape(data, &transform, p).then_some(PickResult::Item { handle: *handle })
            }
            BackendItem::Marker { handle, data } => {
                let transform = self
                    .transform_for(data.y_axis)
                    .or_else(|| self.transform_for(YAxis::Left))?;
                pick_marker(data, &transform, p).then_some(PickResult::Item { handle: *handle })
            }
        }
    }

    fn items_back_to_front(&self) -> Vec<ItemHandle> {
        self.items.iter().map(BackendItem::handle).collect()
    }

    fn replot(&mut self) {
        self.sync_plot_items();
        self.scene_dirty.set(true);
    }

    fn save_graph(&self, path: &std::path::Path, size: (u32, u32)) -> Result<(), Self::SaveError> {
        // The readback renders from the installed GPU state, so pending item
        // mutations must land first (a save can run with no frame in between).
        self.flush_scene();
        crate::render::save::save_graph(&self.render_state, &self.plot, size, path)
    }

    fn save_graph_with_format(
        &self,
        path: &std::path::Path,
        size: (u32, u32),
        format: crate::render::save::SaveFormat,
        dpi: Option<u32>,
    ) -> Result<(), Self::SaveError> {
        self.flush_scene();
        crate::render::save::save_graph_with_format(
            &self.render_state,
            &self.plot,
            size,
            path,
            format,
            dpi,
        )
    }
}

fn apply_alpha(color: Color32, alpha: f32) -> Color32 {
    // Scale the straight alpha by `alpha`, preserving the straight RGB. Reading
    // the premultiplied `color.r()/g()/b()` accessors and re-wrapping via
    // `from_rgba_unmultiplied` would double-premultiply the RGB for translucent
    // colors; `scale_alpha` reads straight RGB.
    crate::core::color::scale_alpha(color, alpha)
}

fn curve_data_from_spec(spec: CurveSpec<'_>) -> CurveData {
    let color = match spec.color {
        CurveColor::Uniform(color) => apply_alpha(color, spec.alpha),
        CurveColor::PerVertex(colors) => colors
            .first()
            .copied()
            .map(|color| apply_alpha(color, spec.alpha))
            .unwrap_or(Color32::WHITE),
    };
    let mut curve = CurveData::new(spec.x.to_vec(), spec.y.to_vec(), color)
        .with_width(spec.line_width)
        .with_line_style(spec.line_style)
        .with_marker_size(spec.symbol_size)
        .with_y_axis(spec.y_axis)
        .with_precision(spec.precision);
    if let CurveColor::PerVertex(colors) = spec.color {
        curve = curve.with_colors(
            colors
                .iter()
                .copied()
                .map(|color| apply_alpha(color, spec.alpha))
                .collect(),
        );
    }
    if let Some(gap_color) = spec.gap_color {
        curve = curve.with_gap_color(gap_color);
    }
    if let Some(symbol) = spec.symbol {
        curve = curve.with_symbol(symbol);
    }
    if let Some(error) = spec.x_error {
        curve = curve.with_x_error(error);
    }
    if let Some(error) = spec.y_error {
        curve = curve.with_y_error(error);
    }
    if spec.fill {
        curve = curve.with_fill(spec.baseline);
    }
    curve
}

/// The full-resolution image of `spec` with its aggregation mode; the level of
/// detail is the backend's to choose at upload (silx `ImageDataAggregated`).
fn image_from_spec(spec: ImageSpec<'_>) -> AggregatedImage {
    let mut image = match spec.pixels {
        ImagePixelsSpec::Scalar {
            width,
            height,
            data,
            colormap,
        } => {
            // silx resolves the range over the item's full data, not the
            // aggregated level of detail.
            let colormap = colormap_for_rendering(*colormap, data);
            let mut img = ImageData::new(width, height, data.to_vec(), colormap);
            img.alpha_map = spec.alpha_map.map(|am| {
                assert_eq!(
                    am.len(),
                    (width as usize) * (height as usize),
                    "alpha_map length must equal width * height"
                );
                am.to_vec()
            });
            img
        }
        // Aggregation is a scalar-data reduction; RGBA images are passed through
        // unaggregated (silx ImageDataAggregated is a scalar density map).
        ImagePixelsSpec::Rgba {
            width,
            height,
            data,
        } => ImageData::rgba(width, height, data.to_vec()),
    };
    image.origin = spec.origin;
    image.scale = spec.scale;
    image.alpha = spec.alpha.clamp(0.0, 1.0);
    image.interpolation = spec.interpolation;
    AggregatedImage::new(image, spec.aggregation)
}

fn triangles_from_spec(spec: TriangleSpec<'_>) -> Triangles {
    Triangles::new(
        spec.x.to_vec(),
        spec.y.to_vec(),
        spec.triangles.to_vec(),
        spec.colors.to_vec(),
    )
    .with_alpha(spec.alpha)
}

fn shape_from_spec(spec: ShapeSpec<'_>) -> Shape {
    let shape = match spec.kind {
        ShapeKind::Polygon => Shape::polygon(spec.x.to_vec(), spec.y.to_vec()),
        ShapeKind::Rectangle => {
            assert!(
                spec.x.len() >= 2 && spec.y.len() >= 2,
                "rectangle shape requires two x and two y coordinates"
            );
            Shape::rectangle(spec.x[0], spec.y[0], spec.x[1], spec.y[1])
        }
        ShapeKind::Polyline => Shape::polyline(spec.x.to_vec(), spec.y.to_vec()),
        ShapeKind::HLine => Shape::hlines(spec.y.to_vec()),
        ShapeKind::VLine => Shape::vlines(spec.x.to_vec()),
    };
    let mut shape = shape
        .with_color(spec.color)
        .with_fill(spec.fill)
        .with_line_style(spec.line_style)
        .with_line_width(spec.line_width)
        .with_overlay(spec.overlay);
    if let Some(gap_color) = spec.gap_color {
        shape = shape.with_gap_color(gap_color);
    }
    shape
}

fn marker_from_spec(spec: MarkerSpec<'_>) -> Marker {
    let mut marker = match (spec.x, spec.y) {
        (Some(x), Some(y)) => {
            // `None` is silx's `symbol=""`: a point drawn as its text only.
            Marker::point(x, y)
                .with_symbol(spec.symbol)
                .with_symbol_size(spec.symbol_size)
        }
        (Some(x), None) => Marker::vline(x),
        (None, Some(y)) => Marker::hline(y),
        (None, None) => panic!("marker requires at least one coordinate"),
    }
    .with_color(spec.color)
    .with_line_style(spec.line_style)
    .with_line_width(spec.line_width)
    .with_y_axis(spec.y_axis)
    .with_draggable(spec.is_draggable)
    .with_constraint(spec.constraint);
    if let Some(text) = spec.text {
        marker = marker.with_text(text);
    }
    if let Some(bg_color) = spec.bg_color {
        marker = marker.with_bgcolor(bg_color);
    }
    if let Some(font) = spec.font {
        marker = marker.with_font(font);
    }
    marker
}

/// The silx curve pick ([`pick_curve_indices`](crate::core::curve_pick::pick_curve_indices))
/// with the picked vertices' data coordinates.
fn pick_curve(data: &CurveData, transform: &Transform, cursor: Pos2) -> Option<PickResult> {
    let indices = crate::core::curve_pick::pick_curve_indices(
        &CurvePickData {
            x: &data.x,
            y: &data.y,
            x_error: data.x_error.as_ref(),
            y_error: data.y_error.as_ref(),
            precision: &data.precision,
        },
        data.line_style.draws_line(),
        data.symbol.is_some().then_some(data.marker_size),
        data.width,
        transform,
        cursor,
    );
    if indices.is_empty() {
        return None;
    }
    Some(PickResult::CurvePoints {
        x: indices.iter().map(|&i| data.x[i]).collect(),
        y: indices.iter().map(|&i| data.y[i]).collect(),
        indices,
    })
}

fn pick_image_pixel(data: &ImageData, transform: &Transform, cursor: Pos2) -> Option<(u32, u32)> {
    let dims = (data.width, data.height);
    let (col, row) = image_index(transform, data.origin, data.scale, dims, cursor)?;
    image_pixel_pickable(data, col, row).then_some((col, row))
}

fn image_pixel_pickable(data: &ImageData, col: u32, row: u32) -> bool {
    if data.alpha <= 0.0 {
        return false;
    }
    match &data.pixels {
        ImagePixels::Scalar { .. } => true,
        ImagePixels::Rgba { data: pixels } => {
            let index = (row as usize)
                .saturating_mul(data.width as usize)
                .saturating_add(col as usize);
            pixels.get(index).is_some_and(|pixel| pixel[3] > 0)
        }
    }
}

/// silx `GLPlotTriangles.pick`: the unique vertex indices of the triangles
/// containing the cursor, ordered from furthest to closest (data distance).
fn pick_triangles(data: &Triangles, transform: &Transform, cursor: Pos2) -> Vec<usize> {
    let (cx, cy) = transform.pixel_to_data(cursor);
    let vertex = |i: u32| {
        let i = i as usize;
        data.x.get(i).zip(data.y.get(i)).map(|(&x, &y)| (x, y))
    };
    let mut points: Vec<usize> = Vec::new();
    for &[a, b, c] in &data.indices {
        let (Some(pa), Some(pb), Some(pc)) = (vertex(a), vertex(b), vertex(c)) else {
            continue;
        };
        let inside = point_in_triangle(
            cursor,
            transform.data_to_pixel(pa.0, pa.1),
            transform.data_to_pixel(pb.0, pb.1),
            transform.data_to_pixel(pc.0, pc.1),
        );
        if inside {
            points.extend([a, b, c].map(|i| i as usize));
        }
    }
    points.sort_unstable();
    points.dedup();
    let dist = |i: usize| {
        let (x, y) = vertex(i as u32).unwrap_or((cx, cy));
        (x - cx).powi(2) + (y - cy).powi(2)
    };
    points.sort_by(|&a, &b| dist(b).total_cmp(&dist(a)));
    points
}

fn pick_shape(shape: &Shape, transform: &Transform, cursor: Pos2) -> bool {
    let tolerance = OVERLAY_PICK_TOLERANCE_PX + shape.line_width.max(1.0) * 0.5;
    match shape.kind {
        ShapeKind::HLine => shape.y.iter().any(|&y| {
            let py = transform.data_to_pixel(transform.x.min, y).y;
            (cursor.y - py).abs() <= tolerance
                && cursor.x >= transform.area.left() - tolerance
                && cursor.x <= transform.area.right() + tolerance
        }),
        ShapeKind::VLine => shape.x.iter().any(|&x| {
            let px = transform.data_to_pixel(x, transform.y.min).x;
            (cursor.x - px).abs() <= tolerance
                && cursor.y >= transform.area.top() - tolerance
                && cursor.y <= transform.area.bottom() + tolerance
        }),
        ShapeKind::Rectangle | ShapeKind::Polygon | ShapeKind::Polyline => {
            let points = shape.screen_points(transform);
            if points.len() < 2 {
                return false;
            }
            if shape.fill && shape.kind != ShapeKind::Polyline && point_in_polygon(cursor, &points)
            {
                return true;
            }

            let close_path = matches!(shape.kind, ShapeKind::Rectangle | ShapeKind::Polygon);
            let open_hit = points
                .windows(2)
                .any(|segment| distance_to_segment(cursor, segment[0], segment[1]) <= tolerance);
            let close_hit = close_path
                && distance_to_segment(cursor, points[points.len() - 1], points[0]) <= tolerance;
            open_hit || close_hit
        }
    }
}

fn pick_marker(marker: &Marker, transform: &Transform, cursor: Pos2) -> bool {
    // Delegates to the pure per-kind hit-test on the marker model so the
    // geometry lives in one place (shared with the interaction-layer drag pick).
    marker.pick(transform, cursor)
}

fn point_in_triangle(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
    let d1 = signed_area(p, a, b);
    let d2 = signed_area(p, b, c);
    let d3 = signed_area(p, c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn point_in_polygon(point: Pos2, points: &[Pos2]) -> bool {
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &current in points {
        let crosses = (current.y > point.y) != (previous.y > point.y);
        if crosses {
            let x = (previous.x - current.x) * (point.y - current.y) / (previous.y - current.y)
                + current.x;
            if point.x < x {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

fn signed_area(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    (a.x - c.x) * (b.y - c.y) - (b.x - c.x) * (a.y - c.y)
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let ab_len_sq = ab.length_sq();
    if ab_len_sq <= f32::EPSILON {
        return p.distance(a);
    }
    let ap = p - a;
    let t = (ap.dot(ab) / ab_len_sq).clamp(0.0, 1.0);
    p.distance(a + t * ab)
}

/// Install [`WgpuResources`] into eframe's `RenderState`. A no-op if already
/// installed (idempotent). Call this at app creation with the `RenderState`
/// obtained from the `CreationContext`.
pub fn install(render_state: &RenderState) {
    let mut renderer = render_state.renderer.write();
    if renderer.callback_resources.get::<WgpuResources>().is_some() {
        return;
    }
    let resources = WgpuResources::new(&render_state.device, render_state.target_format);
    renderer.callback_resources.insert(resources);
}

/// Upload `image` to the GPU and make it the plot's current image. Requires
/// [`install`] to have run first. The image is uploaded once here; the per-frame
/// transform is applied by `ImageCallback`.
pub fn set_image(render_state: &RenderState, plot_id: PlotId, image: &ImageData) {
    set_images(render_state, plot_id, std::slice::from_ref(image));
}

/// Upload `images` to the GPU as the plot's full image set (replacing any
/// existing images), preserving order. Requires [`install`] to have run first.
pub fn set_images(render_state: &RenderState, plot_id: PlotId, images: &[ImageData]) {
    let mut renderer = render_state.renderer.write();
    let res: &mut WgpuResources = renderer
        .callback_resources
        .get_mut()
        .expect("WgpuResources not installed — call rsplot::install() first");
    let gpu_images: Vec<GpuImage> = images
        .iter()
        .map(|image| {
            GpuImage::new(
                &render_state.device,
                &render_state.queue,
                &res.image_pipeline,
                image,
            )
        })
        .collect();
    let plot_data = res.get_or_insert_plot(&render_state.device, plot_id);
    plot_data.images = gpu_images;
    plot_data.reset_order();
}

/// Upload `curve` to the GPU as the plot's sole curve (replacing any existing
/// curves). Requires [`install`] to have run first. The vertices are uploaded
/// once here; the per-frame transform is applied by `CurveCallback`.
pub fn set_curve(render_state: &RenderState, plot_id: PlotId, curve: &CurveData) {
    set_curves(render_state, plot_id, std::slice::from_ref(curve));
}

/// Upload `curves` to the GPU as the plot's full curve set (replacing any
/// existing curves), preserving order. Each curve keeps its own Y-axis binding
/// ([`CurveData::y_axis`]). Requires [`install`] to have run first.
pub fn set_curves(render_state: &RenderState, plot_id: PlotId, curves: &[CurveData]) {
    let mut renderer = render_state.renderer.write();
    let res: &mut WgpuResources = renderer
        .callback_resources
        .get_mut()
        .expect("WgpuResources not installed — call rsplot::install() first");
    let gpu_curves: Vec<GpuCurve> = curves
        .iter()
        .map(|curve| {
            GpuCurve::new(
                &render_state.device,
                &render_state.queue,
                &res.curve_pipeline,
                curve,
            )
        })
        .collect();
    let plot_data = res.get_or_insert_plot(&render_state.device, plot_id);
    plot_data.curves = gpu_curves;
    plot_data.reset_order();
}

/// Re-upload a `w × h` sub-region of the current image at `(x0, y0)` in place
/// (dirty update), reusing the existing texture. `data` is row-major, length
/// `w * h`. A no-op if no image has been set for `plot_id`. This is the
/// partial-write path for live updates (`doc/design.md` §11.7).
pub fn update_image_region(
    render_state: &RenderState,
    plot_id: PlotId,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    data: &[f32],
) {
    let renderer = render_state.renderer.read();
    let res: &WgpuResources = renderer
        .callback_resources
        .get()
        .expect("WgpuResources not installed — call rsplot::install() first");
    if let Some(plot_data) = res.plots.get(&plot_id)
        && let Some(image) = plot_data.images.first()
    {
        image.update_region(&render_state.queue, x0, y0, w, h, data);
    }
}

/// Re-upload the first curve's vertices in place (dirty update). Convenience
/// for single-curve plots; see [`update_curve_at`] for a specific index.
pub fn update_curve(render_state: &RenderState, plot_id: PlotId, curve: &CurveData) {
    update_curve_at(render_state, plot_id, 0, curve);
}

/// Re-upload curve `index`'s vertices in place (dirty update), reusing the
/// existing GPU buffer when the vertex count fits; reallocates only if it grew
/// beyond the allocated capacity. If `index` is past the end (or no such curve
/// exists yet), the curve set is extended so `index` becomes the last curve
/// (`doc/design.md` §11.7).
pub fn update_curve_at(
    render_state: &RenderState,
    plot_id: PlotId,
    index: usize,
    curve: &CurveData,
) {
    let mut renderer = render_state.renderer.write();
    let res: &mut WgpuResources = renderer
        .callback_resources
        .get_mut()
        .expect("WgpuResources not installed — call rsplot::install() first");
    // Try in-place update first (needs mutable access to the existing curve).
    let fits = res
        .plots
        .get_mut(&plot_id)
        .and_then(|d| d.curves.get_mut(index))
        .map(|existing| existing.update(&render_state.queue, curve))
        .unwrap_or(false);
    if !fits {
        let gpu = GpuCurve::new(
            &render_state.device,
            &render_state.queue,
            &res.curve_pipeline,
            curve,
        );
        let plot_data = res.get_or_insert_plot(&render_state.device, plot_id);
        match plot_data.curves.get_mut(index) {
            Some(slot) => *slot = gpu,
            None => {
                plot_data.curves.push(gpu);
                plot_data
                    .order
                    .push(GpuSlot::Curve(plot_data.curves.len() - 1));
            }
        }
    }
}

/// Interleave the plot's uploaded images and curves in `order` (back to
/// front). Call after [`set_images`] / [`set_curves`], which reset the order to
/// "images, then curves".
pub(crate) fn set_draw_order(render_state: &RenderState, plot_id: PlotId, order: &[GpuSlot]) {
    let mut renderer = render_state.renderer.write();
    let res: &mut WgpuResources = renderer
        .callback_resources
        .get_mut()
        .expect("WgpuResources not installed — call rsplot::install() first");
    let plot_data = res.get_or_insert_plot(&render_state.device, plot_id);
    debug_assert!(order.iter().all(|slot| match *slot {
        GpuSlot::Image(i) => i < plot_data.images.len(),
        GpuSlot::Curve(i) => i < plot_data.curves.len(),
    }));
    plot_data.order = order.to_vec();
}

/// Paint callback that fills the data rect with a solid color. This is a
/// lightweight value re-registered by the egui side every frame; the actual GPU
/// resources are looked up from [`WgpuResources`].
pub(crate) struct ClearCallback {
    /// The data-area background; encoded for the target in `prepare`.
    pub color: Color32,
    /// Which plot's GPU data to use.
    pub plot_id: PlotId,
}

impl egui_wgpu::CallbackTrait for ClearCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let res: &mut WgpuResources = resources
            .get_mut()
            .expect("WgpuResources not installed — call rsplot::install() at startup");
        let color = res.encode_color(self.color);
        let plot_data = res.get_or_insert_plot(device, self.plot_id);
        queue.write_buffer(&plot_data.color_uniform, 0, bytemuck::bytes_of(&color));
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let res: &WgpuResources = resources
            .get()
            .expect("WgpuResources not installed — call rsplot::install() at startup");
        if let Some(plot_data) = res.plots.get(&self.plot_id) {
            render_pass.set_pipeline(&res.clear_pipeline);
            render_pass.set_bind_group(0, &plot_data.bind_group, &[]);
            render_pass.draw(0..3, 0..1);
        }
    }
}

/// Draw one curve completely, in silx `GLPlotCurve2D.render` order: fill, error
/// bars, line, markers. Curves are drawn one after the
/// other so a later curve covers an earlier one entirely.
fn draw_curve_unit(
    curve: &GpuCurve,
    render_pass: &mut wgpu::RenderPass<'_>,
    pipeline: &CurvePipeline,
) {
    curve.draw_fill(render_pass, pipeline);
    curve.draw_errorbars(render_pass, pipeline);
    curve.draw(render_pass, pipeline);
    curve.draw_markers(render_pass, pipeline);
}

/// Paint callback that draws a run of the plot's images and curves (`range`
/// of the GPU draw order) with the per-frame data→NDC transform of each item's
/// bound Y axis. A no-op when nothing has been uploaded.
pub(crate) struct DataCallback {
    /// The slots of the plot's GPU draw order this callback draws. A plot
    /// whose items are uploaded without a backend (no draw order to
    /// interleave) draws everything with `0..usize::MAX`.
    pub range: std::ops::Range<usize>,
    /// Left (main) axis data→NDC matrix; used by `YAxis::Left` curves.
    pub ortho_left: OrthoMatrix,
    /// Per-axis scale `[x, y]` for the left axis.
    pub axis_scale_left: [Scale; 2],
    /// Right (y2) axis data→NDC matrix; used by `YAxis::Right` curves.
    pub ortho_right: OrthoMatrix,
    /// Per-axis scale `[x, y]` for the right axis.
    pub axis_scale_right: [Scale; 2],
    /// Per-extra-axis data→NDC matrices, indexed by `YAxis::Extra(n)`. A curve
    /// bound to an index past the end (or to an axis with no range) falls back
    /// to the left axis.
    pub ortho_extra: Vec<OrthoMatrix>,
    /// Per-extra-axis scale `[x, y]`, parallel to [`Self::ortho_extra`].
    pub axis_scale_extra: Vec<[Scale; 2]>,
    /// Data-area size in physical pixels, for the pixel-space line expansion.
    pub viewport_px: [f32; 2],
    /// Visible data-x window `(x_min, x_max)`, shared by both axes, used to
    /// re-decimate large curves for the current view (`doc/design.md` §13 D1).
    pub x_window: (f64, f64),
    /// Number of pixel columns to decimate into (the data-area pixel width), or
    /// `0` to draw every vertex: the default, and forced on a log x-axis where
    /// equal data-x bins are not equal pixel columns.
    pub decimate_columns: u32,
    /// Which plot's GPU data to use.
    pub plot_id: PlotId,
}

impl DataCallback {
    /// Pick the (ortho, axis_scale) pair matching a curve's bound axis.
    fn matrices_for(&self, y_axis: crate::core::transform::YAxis) -> (OrthoMatrix, [Scale; 2]) {
        use crate::core::transform::YAxis;
        match y_axis {
            YAxis::Left => (self.ortho_left, self.axis_scale_left),
            YAxis::Right => (self.ortho_right, self.axis_scale_right),
            // Past-the-end / no-range extra axes fall back to the left matrix.
            YAxis::Extra(n) => match (self.ortho_extra.get(n), self.axis_scale_extra.get(n)) {
                (Some(&o), Some(&l)) => (o, l),
                _ => (self.ortho_left, self.axis_scale_left),
            },
        }
    }
}

impl egui_wgpu::CallbackTrait for DataCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let res: &mut WgpuResources = resources
            .get_mut()
            .expect("WgpuResources not installed — call rsplot::install() at startup");
        let (x_min, x_max) = self.x_window;
        if let Some(plot_data) = res.plots.get_mut(&self.plot_id) {
            let slots = plot_data.slots(&self.range).to_vec();
            for slot in slots {
                match slot {
                    GpuSlot::Image(i) => {
                        plot_data.images[i].write_uniforms(
                            queue,
                            self.ortho_left,
                            self.axis_scale_left,
                        );
                    }
                    GpuSlot::Curve(i) => {
                        let curve = &mut plot_data.curves[i];
                        // Re-decimate to the current view first (a no-op once the
                        // view is steady), recompute the dash arc length for the
                        // view (a no-op for solid lines / a steady view), then
                        // stamp the per-frame uniforms.
                        let (ortho, axis_scale) = self.matrices_for(curve.y_axis);
                        curve.sync_axis_scale(queue, axis_scale);
                        curve.ensure_decimated(queue, x_min, x_max, self.decimate_columns);
                        curve.ensure_arclen(queue, ortho, self.viewport_px);
                        curve.write_uniforms(
                            queue,
                            ortho,
                            self.viewport_px,
                            screen_descriptor.pixels_per_point,
                        );
                    }
                }
            }
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let res: &WgpuResources = resources
            .get()
            .expect("WgpuResources not installed — call rsplot::install() at startup");
        if let Some(plot_data) = res.plots.get(&self.plot_id) {
            for slot in plot_data.slots(&self.range) {
                match *slot {
                    GpuSlot::Image(i) => {
                        plot_data.images[i].draw(render_pass, &res.image_pipeline);
                    }
                    GpuSlot::Curve(i) => {
                        draw_curve_unit(&plot_data.curves[i], render_pass, &res.curve_pipeline);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, Rect, pos2};

    use crate::core::colormap::Colormap;
    use crate::core::curve_pick::DataPrecision;
    use crate::core::items::{Baseline, ErrorBars, LineStyle, Symbol};
    use crate::core::marker::{MarkerConstraint, MarkerFilter, MarkerKind};
    use crate::render::gpu_image::{ImagePixels, InterpolationMode};

    #[test]
    fn curve_spec_conversion_preserves_backend_fields() {
        let x = [0.0, 1.0, 2.0];
        let y = [3.0, 4.0, 5.0];
        let colors = [
            Color32::from_rgba_unmultiplied(10, 20, 30, 200),
            Color32::from_rgba_unmultiplied(40, 50, 60, 200),
            Color32::from_rgba_unmultiplied(70, 80, 90, 200),
        ];
        let spec = CurveSpec {
            x: &x,
            y: &y,
            color: CurveColor::PerVertex(&colors),
            gap_color: Some(Color32::from_rgba_unmultiplied(1, 2, 3, 200)),
            symbol: Some(Symbol::Square),
            line_width: 4.0,
            line_style: LineStyle::Dashed,
            y_axis: YAxis::Right,
            x_error: Some(ErrorBars::Symmetric(0.5)),
            y_error: Some(ErrorBars::PerPoint(vec![0.1, 0.2, 0.3])),
            fill: true,
            alpha: 0.5,
            symbol_size: 9.0,
            baseline: Baseline::PerPoint(vec![1.0, 1.5, 2.0]),
            x_label: None,
            y_label: None,
            precision: DataPrecision::f32(),
        };

        let curve = curve_data_from_spec(spec);
        assert_eq!(curve.precision, DataPrecision::f32());
        assert_eq!(curve.x, x);
        assert_eq!(curve.y, y);
        assert_eq!(curve.color, apply_alpha(colors[0], 0.5));
        assert_eq!(
            curve.colors,
            Some(vec![
                apply_alpha(colors[0], 0.5),
                apply_alpha(colors[1], 0.5),
                apply_alpha(colors[2], 0.5),
            ])
        );
        // silx BackendOpenGL.addCurve scales the line and fill colors by alpha
        // but passes `gapcolor` through unchanged.
        assert_eq!(
            curve.gap_color,
            Some(Color32::from_rgba_unmultiplied(1, 2, 3, 200))
        );
        assert_eq!(curve.symbol, Some(Symbol::Square));
        assert_eq!(curve.width, 4.0);
        assert_eq!(curve.line_style, LineStyle::Dashed);
        assert_eq!(curve.y_axis, YAxis::Right);
        assert_eq!(curve.x_error, Some(ErrorBars::Symmetric(0.5)));
        assert_eq!(
            curve.y_error,
            Some(ErrorBars::PerPoint(vec![0.1, 0.2, 0.3]))
        );
        assert!(curve.fill);
        assert_eq!(curve.baseline, Baseline::PerPoint(vec![1.0, 1.5, 2.0]));
        assert_eq!(curve.marker_size, 9.0);
    }

    #[test]
    fn image_spec_conversion_sets_geometry_and_alpha() {
        let pixels = [0.0, 1.0, 2.0, 3.0];
        let mut spec = ImageSpec::scalar(2, 2, &pixels, Colormap::viridis(0.0, 3.0));
        spec.origin = (10.0, 20.0);
        spec.scale = (0.5, 2.0);
        spec.alpha = 1.5;
        let image = image_from_spec(spec).displayed((1, 1));

        assert_eq!(image.width, 2);
        assert_eq!(image.height, 2);
        assert_eq!(image.origin, (10.0, 20.0));
        assert_eq!(image.scale, (0.5, 2.0));
        assert_eq!(image.alpha, 1.0);
        assert_eq!(image.interpolation, InterpolationMode::Nearest);
        match image.pixels {
            ImagePixels::Scalar { data, .. } => assert_eq!(data, pixels),
            ImagePixels::Rgba { .. } => panic!("expected scalar image"),
        }
    }

    #[test]
    fn image_spec_conversion_aggregates_and_scales() {
        // A 4×4 field aggregated by 2×2 MAX -> 2×2, with the scale multiplied by
        // the block factor so the image keeps the same data-space extent (silx
        // ImageDataAggregated: scale = sx*lodx, sy*lody).
        #[rustfmt::skip]
        let pixels = [
            0.0,  1.0,  2.0,  3.0,
            4.0,  5.0,  6.0,  7.0,
            8.0,  9.0,  10.0, 11.0,
            12.0, 13.0, 14.0, 15.0,
        ];
        let mut spec = ImageSpec::scalar(4, 4, &pixels, Colormap::viridis(0.0, 15.0))
            .with_aggregation(AggregationMode::Max);
        spec.scale = (1.0, 3.0);
        let image = image_from_spec(spec).displayed((2, 2));

        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(image.scale, (2.0, 6.0)); // (1*2, 3*2)
        match image.pixels {
            ImagePixels::Scalar { data, .. } => assert_eq!(data, vec![5.0, 7.0, 13.0, 15.0]),
            ImagePixels::Rgba { .. } => panic!("expected scalar image"),
        }
    }

    #[test]
    fn marker_spec_conversion_selects_kind_and_style() {
        let marker = marker_from_spec(MarkerSpec {
            x: Some(1.0),
            y: Some(2.0),
            text: Some("peak"),
            color: Color32::RED,
            symbol: Some(Symbol::Diamond),
            symbol_size: 11.0,
            line_style: LineStyle::Dotted,
            line_width: 3.0,
            y_axis: YAxis::Right,
            bg_color: Some(Color32::BLACK),
            font: None,
            is_draggable: true,
            constraint: MarkerConstraint::Vertical,
        });

        assert_eq!(
            marker.kind,
            MarkerKind::Point {
                x: 1.0,
                y: 2.0,
                symbol: Some(Symbol::Diamond),
                size: 11.0,
            }
        );
        assert_eq!(marker.text.as_deref(), Some("peak"));
        assert_eq!(marker.color, Color32::RED);
        assert_eq!(marker.bgcolor, Some(Color32::BLACK));
        assert_eq!(marker.line_style, LineStyle::Dotted);
        assert_eq!(marker.line_width, 3.0);
        assert_eq!(marker.y_axis, YAxis::Right);
        assert!(marker.is_draggable);
        assert_eq!(marker.constraint, MarkerConstraint::Vertical);
    }

    #[test]
    fn marker_accepts_full_symbol_catalog_not_just_the_old_seven() {
        // Markers share the curve `Symbol` catalog (silx `Marker` is a
        // `SymbolMixIn`). `CaretUp` was unreachable under the deleted 7-variant
        // `MarkerSymbol`; it must now round-trip through the spec conversion.
        let marker = marker_from_spec(MarkerSpec {
            x: Some(0.0),
            y: Some(0.0),
            text: None,
            color: Color32::WHITE,
            symbol: Some(Symbol::CaretUp),
            symbol_size: 8.0,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            y_axis: YAxis::Left,
            bg_color: None,
            font: None,
            is_draggable: false,
            constraint: MarkerConstraint::None,
        });
        assert_eq!(
            marker.kind,
            MarkerKind::Point {
                x: 0.0,
                y: 0.0,
                symbol: Some(Symbol::CaretUp),
                size: 8.0,
            }
        );
    }

    #[test]
    fn image_pick_uses_origin_scale_and_transform() {
        let image = ImageData::new(4, 3, vec![0.0; 12], Colormap::viridis(0.0, 1.0));
        let transform = Transform::new(
            0.0,
            4.0,
            0.0,
            3.0,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
        );

        assert_eq!(
            pick_image_pixel(&image, &transform, pos2(450.0, 150.0)),
            None
        );
        assert_eq!(
            pick_image_pixel(&image, &transform, pos2(150.0, 150.0)),
            Some((1, 1))
        );

        let rgba = ImageData::rgba(
            2,
            1,
            vec![
                Color32::from_rgba_unmultiplied(255, 0, 0, 0).to_srgba_unmultiplied(),
                Color32::from_rgba_unmultiplied(255, 0, 0, 128).to_srgba_unmultiplied(),
            ],
        );
        let rgba_transform = Transform::new(
            0.0,
            2.0,
            0.0,
            1.0,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0)),
        );
        assert_eq!(
            pick_image_pixel(&rgba, &rgba_transform, pos2(50.0, 50.0)),
            None
        );
        assert_eq!(
            pick_image_pixel(&rgba, &rgba_transform, pos2(150.0, 50.0)),
            Some((1, 0))
        );
    }

    #[test]
    fn overlay_pick_helpers_cover_shapes_markers_and_triangles() {
        let transform = Transform::new(
            0.0,
            10.0,
            0.0,
            10.0,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)),
        );

        let shape = Shape::rectangle(2.0, 2.0, 4.0, 4.0).with_line_width(2.0);
        assert!(pick_shape(&shape, &transform, pos2(20.0, 70.0)));
        assert!(!pick_shape(&shape, &transform, pos2(80.0, 20.0)));

        let filled_shape = Shape::rectangle(2.0, 2.0, 4.0, 4.0).with_fill(true);
        assert!(pick_shape(&filled_shape, &transform, pos2(30.0, 70.0)));

        let marker = Marker::point(5.0, 5.0).with_symbol_size(10.0);
        assert!(pick_marker(&marker, &transform, pos2(51.0, 49.0)));
        assert!(!pick_marker(&marker, &transform, pos2(80.0, 20.0)));

        let tris = Triangles::new(
            vec![1.0, 6.0, 1.0],
            vec![1.0, 1.0, 6.0],
            vec![[0, 1, 2]],
            vec![Color32::RED, Color32::GREEN, Color32::BLUE],
        );
        // Inside: all three corners, furthest first (data (2.5, 2.5)).
        assert_eq!(
            pick_triangles(&tris, &transform, pos2(25.0, 75.0)),
            vec![1, 2, 0]
        );
        assert!(pick_triangles(&tris, &transform, pos2(90.0, 10.0)).is_empty());
    }

    #[test]
    fn pick_triangles_sorts_unique_points_furthest_to_closest() {
        let transform = Transform::new(
            0.0,
            10.0,
            0.0,
            10.0,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)),
        );
        // Two triangles sharing the edge 1-2; the cursor at data (5, 1) is in
        // the first only. Vertex 3 belongs to the unpicked triangle.
        let tris = Triangles::new(
            vec![0.0, 8.0, 0.0, 8.0],
            vec![0.0, 0.0, 8.0, 8.0],
            vec![[0, 1, 2], [1, 3, 2]],
            vec![Color32::RED; 4],
        );
        // Distances from (5, 1): v1 = 3.16, v0 = 5.10, v2 = 8.54.
        assert_eq!(
            pick_triangles(&tris, &transform, pos2(50.0, 90.0)),
            vec![2, 0, 1]
        );
    }

    fn right_axis_backend() -> WgpuBackend {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        WgpuBackend::new(&rs, 0)
    }

    const XS: [f64; 2] = [0.0, 1.0];

    fn right_curve() -> CurveSpec<'static> {
        let mut spec = CurveSpec::new(&XS, &XS, Color32::RED);
        spec.y_axis = YAxis::Right;
        spec
    }

    fn right_marker() -> MarkerSpec<'static> {
        MarkerSpec {
            x: Some(0.5),
            y: Some(0.5),
            text: None,
            color: Color32::RED,
            symbol: Some(Symbol::Cross),
            symbol_size: 7.0,
            line_style: LineStyle::Solid,
            line_width: 1.0,
            y_axis: YAxis::Right,
            bg_color: None,
            font: None,
            is_draggable: false,
            constraint: MarkerConstraint::None,
        }
    }

    /// silx `_addMarker` runs the new marker's position through its constraint
    /// (PlotWidget.py:2036-2040).
    #[test]
    fn add_marker_applies_the_constraint_to_the_initial_position() {
        let mut backend = right_axis_backend();
        let mut spec = right_marker();
        spec.x = Some(0.4);
        spec.y = Some(0.6);
        spec.constraint =
            MarkerConstraint::Custom(MarkerFilter::new(|x, y| (x.round(), y.round())));
        let handle = backend.add_marker(spec);
        let marker = backend.marker(handle).expect("added");
        assert_eq!(marker.position(), (0.0, 1.0));
    }

    /// silx `pickItem` picks nothing from outside the data area
    /// (BackendOpenGL.py:1362-1367).
    #[test]
    fn pick_item_misses_outside_the_data_area() {
        let mut backend = right_axis_backend();
        let pixels = [0.0; 4];
        let colormap = Colormap::viridis(0.0, 1.0);
        let image = backend.add_image(ImageSpec::scalar(2, 2, &pixels, colormap));
        let curve = backend.add_curve(CurveSpec::new(&XS, &XS, Color32::RED));
        backend.plot.limits = (0.0, 1.0, 0.0, 1.0);
        let area = Rect::from_min_max(pos2(100.0, 100.0), pos2(200.0, 200.0));
        backend.last_data_area = Some(area);
        // Inside, at the curve's first vertex; then one pixel left of it.
        for item in [image, curve] {
            assert!(backend.pick_item(pos2(100.0, 200.0), item).is_some());
            assert_eq!(backend.pick_item(pos2(99.0, 200.0), item), None);
        }
    }

    #[test]
    fn hiding_the_only_right_curve_keeps_the_right_axis() {
        // silx undraws a hidden curve and recomputes `isY2Axis` from the
        // plot's items, the hidden curve among them (items/core.py:493-499).
        let mut backend = right_axis_backend();
        let curve = backend.add_curve(right_curve());
        assert!(backend.plot().has_right_axis());
        assert!(backend.set_item_visible(curve, false));
        assert!(backend.plot().has_right_axis());
    }

    #[test]
    fn removing_a_hidden_right_curve_leaves_the_right_axis() {
        // A hidden curve has no renderer for silx's `remove` to recompute on.
        let mut backend = right_axis_backend();
        let curve = backend.add_curve(right_curve());
        assert!(backend.set_item_visible(curve, false));
        assert!(backend.remove(curve));
        assert!(backend.plot().has_right_axis());
    }

    #[test]
    fn removing_the_last_right_curve_keeps_the_axis_of_a_right_marker() {
        let mut backend = right_axis_backend();
        let curve = backend.add_curve(right_curve());
        backend.add_marker(right_marker());
        assert!(backend.remove(curve));
        assert!(backend.plot().has_right_axis());
    }

    #[test]
    fn a_right_marker_alone_draws_no_right_axis() {
        // silx `addMarker` and the removal of a marker leave `isY2Axis` alone
        // (BackendOpenGL.py:1201-1234, 1252-1253).
        let mut backend = right_axis_backend();
        let marker = backend.add_marker(right_marker());
        assert!(!backend.plot().has_right_axis());
        assert!(backend.remove(marker));
        assert!(!backend.plot().has_right_axis());
    }

    #[test]
    fn a_host_answers_for_its_items_when_a_right_curve_is_removed() {
        // silx's `PlotWidget` removes hidden items from the backend, so its own
        // items, not the backend's, say what is left on the right axis.
        let mut backend = right_axis_backend();
        let left = backend.add_curve(CurveSpec::new(&XS, &XS, Color32::RED));
        let right = backend.add_curve(right_curve());
        assert!(backend.remove_hosted(left, || unreachable!("left curve")));
        assert!(backend.remove_hosted(right, || true));
        assert!(backend.plot().has_right_axis());
        let right = backend.add_curve(right_curve());
        assert!(backend.remove_hosted(right, || false));
        assert!(!backend.plot().has_right_axis());
    }
}
