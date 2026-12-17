//! GPU-side curve: the shared curve pipeline and uploaded polylines.
//!
//! [`CurveData`] is the CPU spec (mirrors silx `addCurve`: x/y arrays + color +
//! width + Y-axis binding). [`CurvePipeline`] holds the thick-line pipeline
//! shared across curves. [`GpuCurve`] owns one curve's point storage buffer +
//! params + bind group and persists across frames in `WgpuResources`.
//!
//! Each segment of the polyline is expanded in the vertex shader into a
//! screen-space quad (two triangles) of the curve's pixel width, so the line is
//! a uniform thickness regardless of the data aspect ratio. The points are read
//! from a read-only storage buffer; the draw is `6 × segment count` vertices,
//! no vertex buffer. In-place re-upload (`GpuCurve::update`) reuses the buffer
//! for live updates. Optional markers and per-vertex color are supported.
//! Analytical AA is applied in the fragment shader via a 1-px feather zone
//! (each quad is expanded 1 px and alpha fades to zero at the outer edge).

use std::num::NonZeroU64;

use egui::Color32;
use egui_wgpu::wgpu;

use crate::core::curve_pick::{CurvePickData, DataPrecision, StoredCurve};
use crate::core::items::{
    Baseline, DEFAULT_DOTS_PER_INCH, DEFAULT_PLOT_SYMBOL_SIZE, ErrorBars, LineStyle, Symbol,
    points_to_px,
};

use crate::core::decimate::min_max_decimate_indices;
use crate::core::transform::{DataOffset, GL_TIE_SHIFT, OrthoMatrix, Scale, YAxis};

/// Identity ortho matrix; replaced every frame by the widget's transform.
const IDENTITY: OrthoMatrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Blend for pipelines whose fragment output is premultiplied (the color is
/// premultiplied on the CPU, and curve/line-cap shaders also multiply by their
/// coverage `aa`). Source factor One, so alpha is not applied a second time.
const SHADER_PREMULTIPLIED_BLEND: wgpu::BlendState = super::blend::PREMULTIPLIED;

/// Decimation bins per pixel column. silx draws every vertex; one min/max
/// stroke per column leaves visible gaps where silx's overlapping strokes
/// are solid, so bins are sub-pixel.
const DECIMATE_BINS_PER_PX: u32 = 16;

fn decimation_bins(columns: u32) -> u32 {
    columns.saturating_mul(DECIMATE_BINS_PER_PX)
}

/// Params block for the curve shader. Field order is laid out so the natural
/// `repr(C)` offsets coincide with WGSL std140 alignment (all `vec4`s first at
/// 16-aligned offsets, then `vec2`s at 8-aligned, then scalars): mat4 @0, vec4
/// @64, vec4 @80, vec4 @96, vec2 @112, f32 @120/124/128/132, padded to the
/// 16-byte struct alignment; total 144. Matches `Params` in `curve.wgsl`.
///
/// Every per-curve params block (this one and the marker/fill/error-bar
/// ones) is bound as a read-only *storage* buffer, not a uniform. On Windows'
/// DX12 backend with the WARP software adapter (a GPU-less VM) every curve in
/// a pass read the last curve's uniform block — all curves took the last
/// curve's colour — while storage reads stayed per-curve correct; Vulkan on
/// hardware and on lavapipe never showed it. The blocks hold only
/// mat4/vec4/vec2/scalars (no arrays, no vec3), so the uniform and storage
/// layouts coincide and the `repr(C)` structs are unchanged.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CurveParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    /// Fill color for dashed-line gaps (premultiplied, in the target's encoding
    /// per [`gpu_color`]); used only when `use_gap_color` is set.
    gap_color: [f32; 4],
    /// Dash pattern as cumulative boundaries in physical pixels: a fragment at
    /// phase `p` is "on" when `p < .x` or `.y <= p < .z`; `.w` is the period.
    /// All zero means a solid line (no dashing).
    dash_cum: [f32; 4],
    /// Data-area size in physical pixels (for the pixel-space quad expansion).
    viewport_px: [f32; 2],
    /// Half the line width, in physical pixels.
    half_width_px: f32,
    /// 1.0 to take each vertex's color from the per-vertex color buffer, else
    /// 0.0 to use the uniform `color`.
    use_vertex_color: f32,
    /// Phase offset (physical pixels) added to the arc length before the dash
    /// test.
    dash_offset: f32,
    /// 1.0 to fill dash gaps with `gap_color`, else 0.0 to discard them.
    use_gap_color: f32,
    _pad: [f32; 2],
}

impl LineStyle {
    /// Whether this style draws a dash pattern (any width).
    fn is_dashed(&self) -> bool {
        self.dash_spec(1.0).is_some()
    }

    /// The dash pattern for the given dash unit as `(cumulative boundaries,
    /// phase offset)`, or `None` for a solid (un-dashed) line. `unit_px` is the
    /// line width in framebuffer pixels (silx `width / 72 * dpi`). The boundaries
    /// encode up to two on/off pairs: a fragment at phase `p` is "on" when
    /// `p <= cum[0]` or `cum[1] <= p <= cum[2]`; `cum[3]` is the period.
    fn dash_spec(&self, unit_px: f32) -> Option<([f32; 4], f32)> {
        let (offset, p) = self.dash_lengths(unit_px)?;
        let cum = [
            p[0],
            p[0] + p[1],
            p[0] + p[1] + p[2],
            p[0] + p[1] + p[2] + p[3],
        ];
        Some((cum, offset))
    }
}

/// Format of a fill's parity mask: blendable, one channel.
const FILL_MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The parity mask of a fill that can cover a pixel twice, sized to the data
/// area it was last drawn for.
struct FillMask {
    size: [u32; 2],
    view: wgpu::TextureView,
    composite: wgpu::BindGroup,
}

impl FillMask {
    fn new(
        device: &wgpu::Device,
        pipeline: &CurvePipeline,
        fill_params: &wgpu::Buffer,
        size: [u32; 2],
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rsplot fill mask"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FILL_MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let composite = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot fill composite bind group"),
            layout: &pipeline.fill_composite_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fill_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        Self {
            size,
            view,
            composite,
        }
    }
}

/// Params block for the fill shader: mat4 @0, vec4 @64; total 80. Matches
/// `Params` in `fill.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FillParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
}

/// Params block for the error-bar shader. Same layout as the marker block up
/// to the line width: mat4 @0, vec4 @64, vec2 @80, f32 @88/92; total 96.
/// Matches `Params` in `errorbars.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ErrorBarParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    viewport_px: [f32; 2],
    /// Half the error-bar line width, in physical pixels.
    half_width_px: f32,
    /// Half the end-cap length, in physical pixels.
    cap_half_px: f32,
}

/// Params block for the marker shader. Layout matches `Params` in
/// `markers.wgsl` (std140: mat4 @0, vec4 @64, vec2 @80, f32 @88, u32 @92,
/// f32 @96; padded to 112, see the `marker_params_size_unchanged` test).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MarkerParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    viewport_px: [f32; 2],
    /// Half the marker size, in physical pixels.
    half_size_px: f32,
    /// Symbol code; see [`Symbol::code`].
    symbol: u32,
    /// 1.0 to take each marker's color from the per-vertex color buffer
    /// (binding 2), else 0.0 to use the uniform `color`.
    use_vertex_color: f32,
    /// [`GL_TIE_SHIFT`] in physical pixels, which the symbol shading undoes.
    tie_shift_px: f32,
    _pad: [f32; 2],
}

/// A polyline to draw, in data coordinates. `x[i], y[i]` is vertex `i`; the
/// vertices are connected in order.
#[derive(Clone, Debug)]
pub struct CurveData {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub color: Color32,
    /// Per-vertex line color (silx per-point color), one entry per `x`/`y`
    /// vertex. `None` draws the whole line in the single [`Self::color`]; when
    /// set, the segment between two vertices is a gradient between their colors.
    /// Mutually exclusive with decimation (the envelope would unalign colors),
    /// so a per-vertex-colored curve always draws at full resolution.
    pub colors: Option<Vec<Color32>>,
    /// Line stroke style (silx `linestyle`). [`LineStyle::Solid`] by default.
    /// Any dashed style also disables decimation so the dash phase stays
    /// continuous over the full-resolution geometry.
    pub line_style: LineStyle,
    /// Fill color for dashed-line gaps (silx `gapcolor`). `None` leaves the
    /// gaps transparent; only meaningful with a dashed [`Self::line_style`].
    pub gap_color: Option<Color32>,
    /// Fill the area between the curve and its [`Self::baseline`] with the curve
    /// color (silx `fill`). `false` by default. Disables decimation so the fill
    /// band stays aligned with the baseline.
    pub fill: bool,
    /// The y target a filled curve extends to (silx `baseline`).
    /// [`Baseline::Scalar(0.0)`](Baseline::Scalar) by default; only used when
    /// [`Self::fill`] is set.
    pub baseline: Baseline,
    /// X-direction error bars drawn at each vertex (silx `xerror`), or `None`.
    pub x_error: Option<ErrorBars>,
    /// Y-direction error bars drawn at each vertex (silx `yerror`), or `None`.
    pub y_error: Option<ErrorBars>,
    /// Line width in physical pixels (`doc/design.md` §12·§13 B1).
    pub width: f32,
    /// Marker symbol drawn at each vertex, or `None` for a line only.
    pub symbol: Option<Symbol>,
    /// Marker size (full extent) in physical pixels.
    pub marker_size: f32,
    /// Which Y axis this curve is plotted against (left by default).
    pub y_axis: YAxis,
    /// The float width of the caller's data, which decides the vertices the
    /// silx curve pick compares; [`DataPrecision::F64`] by default.
    pub precision: DataPrecision,
}

impl CurveData {
    /// Build a curve from equal-length x/y arrays with the given line color, a
    /// 1px width, no markers, plotted against the main left Y axis.
    pub fn new(x: Vec<f64>, y: Vec<f64>, color: Color32) -> Self {
        assert_eq!(x.len(), y.len(), "x and y must have equal length");
        Self {
            x,
            y,
            color,
            colors: None,
            line_style: LineStyle::Solid,
            gap_color: None,
            fill: false,
            baseline: Baseline::Scalar(0.0),
            x_error: None,
            y_error: None,
            width: 1.0,
            symbol: None,
            marker_size: DEFAULT_PLOT_SYMBOL_SIZE,
            y_axis: YAxis::Left,
            precision: DataPrecision::F64,
        }
    }

    /// Color each vertex individually; each segment is a gradient between its
    /// two endpoint colors (silx per-point color). `colors` must have one entry
    /// per vertex (same length as `x`/`y`). Setting this disables decimation
    /// for the curve so colors stay aligned with their vertices.
    pub fn with_colors(mut self, colors: Vec<Color32>) -> Self {
        assert_eq!(
            colors.len(),
            self.x.len(),
            "colors must have one entry per vertex"
        );
        self.colors = Some(colors);
        self
    }

    /// Set the line stroke style (silx `linestyle`).
    pub fn with_line_style(mut self, style: LineStyle) -> Self {
        self.line_style = style;
        self
    }

    /// Fill dashed-line gaps with `color` instead of leaving them transparent
    /// (silx `gapcolor`). Only visible with a dashed [`Self::line_style`].
    pub fn with_gap_color(mut self, color: Color32) -> Self {
        self.gap_color = Some(color);
        self
    }

    /// Fill the area between the curve and `baseline` with the curve color
    /// (silx `fill` + `baseline`). A [`Baseline::PerPoint`] must have one entry
    /// per vertex. Setting this disables decimation so the fill stays aligned.
    pub fn with_fill(mut self, baseline: Baseline) -> Self {
        if let Baseline::PerPoint(vs) = &baseline {
            assert_eq!(
                vs.len(),
                self.x.len(),
                "per-point baseline must have one entry per vertex"
            );
        }
        self.fill = true;
        self.baseline = baseline;
        self
    }

    /// Draw x-direction error bars at each vertex (silx `xerror`). A per-point
    /// or asymmetric error must have one entry per vertex.
    pub fn with_x_error(mut self, error: ErrorBars) -> Self {
        error.check_len(self.x.len());
        self.x_error = Some(error);
        self
    }

    /// Draw y-direction error bars at each vertex (silx `yerror`). A per-point
    /// or asymmetric error must have one entry per vertex.
    pub fn with_y_error(mut self, error: ErrorBars) -> Self {
        error.check_len(self.y.len());
        self.y_error = Some(error);
        self
    }

    /// Set the line width in physical pixels (clamped to ≥ 0).
    pub fn with_width(mut self, width: f32) -> Self {
        self.width = width.max(0.0);
        self
    }

    /// Draw `symbol` markers at each vertex (size via [`Self::with_marker_size`]).
    pub fn with_symbol(mut self, symbol: Symbol) -> Self {
        self.symbol = Some(symbol);
        self
    }

    /// Set the marker size (full extent) in physical pixels (clamped to ≥ 0).
    pub fn with_marker_size(mut self, size: f32) -> Self {
        self.marker_size = size.max(0.0);
        self
    }

    /// Bind this curve to the given Y axis (left or right/y2).
    pub fn with_y_axis(mut self, y_axis: YAxis) -> Self {
        self.y_axis = y_axis;
        self
    }

    /// Mark the caller's data as float32 or float64 (see [`Self::precision`]).
    pub fn with_precision(mut self, precision: DataPrecision) -> Self {
        self.precision = precision;
        self
    }
}

/// The render pipelines shared by all curves: the thick-line, marker, fill, and
/// error-bar pipelines. The line layout has the curve params at binding 0, the
/// points storage buffer at binding 1, a per-vertex color buffer at binding 2,
/// and the dash arc length at binding 3. The marker, fill, and error-bar
/// pipelines each have their own minimal layout (so the line layout can grow
/// without affecting them): the marker layout is params + points; the fill
/// layout is params + points + baseline; the error-bar layout is params +
/// segments.
pub struct CurvePipeline {
    pub(crate) pipeline: wgpu::RenderPipeline,
    pub(crate) marker_pipeline: wgpu::RenderPipeline,
    pub(crate) fill_pipeline: wgpu::RenderPipeline,
    fill_parity_pipeline: wgpu::RenderPipeline,
    fill_composite_pipeline: wgpu::RenderPipeline,
    fill_composite_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) errorbar_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    marker_bind_group_layout: wgpu::BindGroupLayout,
    fill_bind_group_layout: wgpu::BindGroupLayout,
    errorbar_bind_group_layout: wgpu::BindGroupLayout,
    /// Whether the render target is an sRGB format; selects the colour encoding
    /// the curves are uploaded in (see [`gpu_color`]).
    pub(crate) srgb_target: bool,
}

impl CurvePipeline {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot curve"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/gl_line.wgsl"),
                    include_str!("shaders/curve.wgsl")
                )
                .into(),
            ),
        });
        let marker_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot markers"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/markers.wgsl").into()),
        });
        let fill_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot fill"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fill.wgsl").into()),
        });
        let errorbar_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot errorbars"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/gl_line.wgsl"),
                    include_str!("shaders/errorbars.wgsl")
                )
                .into(),
            ),
        });

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rsplot curve bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<CurveParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    // The polyline points, read in the vertex shader for quad expansion.
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 2]>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Per-vertex line colors (premultiplied RGBA, target encoding), read in
                    // the vertex shader; a 1-element placeholder when unused.
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 4]>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Per-vertex cumulative pixel arc length for dashing, read in
                    // the vertex shader; a 1-element placeholder when not dashed.
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(std::mem::size_of::<f32>() as u64),
                        },
                        count: None,
                    },
                ],
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rsplot curve layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        // Markers have their own minimal layout (params at 0 + points at 1 +
        // per-vertex colors at 2) so the curve params/layout can grow dashes,
        // etc. without forcing the marker params to match the curve params'
        // size or carry dead curve-only bindings.
        let marker_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rsplot marker bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<MarkerParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 2]>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Per-vertex marker colors (premultiplied RGBA, target encoding), read
                    // in the vertex shader; a 1-element placeholder when unused.
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 4]>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });
        let marker_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rsplot marker layout"),
                bind_group_layouts: &[Some(&marker_bind_group_layout)],
                immediate_size: 0,
            });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot curve pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                // No vertex buffers: positions come from the storage buffer and
                // each vertex is derived from its index.
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(SHADER_PREMULTIPLIED_BLEND),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            // Triangle list: two triangles (6 vertices) per polyline segment.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Marker pipeline: its own minimal layout, one quad (6 vertices) per point.
        let marker_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot marker pipeline"),
            layout: Some(&marker_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &marker_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &marker_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(SHADER_PREMULTIPLIED_BLEND),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Fill pipeline: its own layout (fill params at 0, the shared points at
        // 1, the baseline at 2). Two data-space triangles per segment.
        let fill_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rsplot fill bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<FillParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 2]>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Per-vertex baseline y; a 1-element placeholder when unfilled.
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(std::mem::size_of::<f32>() as u64),
                        },
                        count: None,
                    },
                ],
            });
        let fill_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rsplot fill layout"),
            bind_group_layouts: &[Some(&fill_bind_group_layout)],
            immediate_size: 0,
        });
        let fill_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot fill pipeline"),
            layout: Some(&fill_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &fill_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &fill_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(SHADER_PREMULTIPLIED_BLEND),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // A fill that can cover a pixel twice goes through a parity mask
        // (`fill.wgsl`): the same triangles into the mask, then one triangle
        // reading it.
        let invert = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::OneMinusDst,
            dst_factor: wgpu::BlendFactor::OneMinusSrc,
            operation: wgpu::BlendOperation::Add,
        };
        let fill_parity_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot fill parity pipeline"),
            layout: Some(&fill_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &fill_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &fill_shader,
                entry_point: Some("fs_parity"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FILL_MASK_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: invert,
                        alpha: invert,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let fill_composite_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rsplot fill composite bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<FillParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });
        let fill_composite_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rsplot fill composite layout"),
                bind_group_layouts: &[Some(&fill_composite_bind_group_layout)],
                immediate_size: 0,
            });
        let fill_composite_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("rsplot fill composite pipeline"),
                layout: Some(&fill_composite_layout),
                vertex: wgpu::VertexState {
                    module: &fill_shader,
                    entry_point: Some("vs_composite"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &fill_shader,
                    entry_point: Some("fs_composite"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(SHADER_PREMULTIPLIED_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        // Error-bar pipeline: its own layout (error-bar params at 0, the segment
        // endpoints at 1). Two triangles (6 vertices) per segment, like the line.
        let errorbar_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("rsplot errorbar bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<ErrorBarParams>() as u64,
                            ),
                        },
                        count: None,
                    },
                    // Segment endpoints `[anchor_x, anchor_y, offset_px_x,
                    // offset_px_y]`, two per segment; a 1-element placeholder when
                    // the curve has no error bars.
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<[f32; 4]>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });
        let errorbar_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rsplot errorbar layout"),
                bind_group_layouts: &[Some(&errorbar_bind_group_layout)],
                immediate_size: 0,
            });
        let errorbar_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot errorbar pipeline"),
            layout: Some(&errorbar_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &errorbar_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &errorbar_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(SHADER_PREMULTIPLIED_BLEND),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            marker_pipeline,
            fill_pipeline,
            fill_parity_pipeline,
            fill_composite_pipeline,
            fill_composite_bind_group_layout,
            errorbar_pipeline,
            bind_group_layout,
            marker_bind_group_layout,
            fill_bind_group_layout,
            errorbar_bind_group_layout,
            srgb_target: target_format.is_srgb(),
        }
    }
}

/// One uploaded curve's GPU resources, persisting across frames.
pub struct GpuCurve {
    points: wgpu::Buffer,
    /// Points currently in the buffer prefix `[0, count)` and drawn this frame
    /// (the full set, or a decimated envelope when [`Self::ensure_decimated`]
    /// has reduced it).
    count: u32,
    /// Points the buffer can hold; an in-place [`Self::update`] up to this many
    /// points reuses the buffer instead of reallocating. Sized to the full
    /// source, so any decimated envelope (≤ source length) always fits.
    capacity: u32,
    params: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Per-vertex color storage buffer (binding 2). Holds `count` colors when
    /// [`Self::vertex_color`] is set; otherwise a 1-element placeholder.
    vcolors: wgpu::Buffer,
    /// Colors the `vcolors` buffer can hold; `0` when the curve was created with
    /// no per-vertex colors (the placeholder), forcing a realloc on first use.
    colors_capacity: u32,
    /// Whether to draw with per-vertex color (the `use_vertex_color` flag).
    vertex_color: bool,
    /// Per-vertex cumulative pixel arc length (binding 3), recomputed on a view
    /// change by [`Self::ensure_arclen`] for dashed curves; a 1-element
    /// placeholder otherwise.
    arclen: wgpu::Buffer,
    /// Arc-length entries the `arclen` buffer can hold; `0` for the placeholder
    /// (non-dashed at creation), forcing a realloc when the curve becomes dashed.
    arclen_capacity: u32,
    /// The `(ortho, viewport_px)` the arc length was last computed for, or
    /// `None` when never computed; lets [`Self::ensure_arclen`] skip
    /// recomputation when the view is unchanged.
    arclen_key: Option<ArclenKey>,
    /// Marker params + bind group (shares the points buffer at binding 1).
    marker_params: wgpu::Buffer,
    marker_bind_group: wgpu::BindGroup,
    /// Whether to draw the fill band between the curve and its baseline.
    fill: bool,
    /// Per-vertex baseline y (binding 2 of the fill layout); holds `count`
    /// entries when [`Self::fill`] is set, else a 1-element placeholder.
    baseline_buf: wgpu::Buffer,
    /// Baseline entries the `baseline_buf` can hold; `0` for the placeholder
    /// (unfilled at creation), forcing a realloc when the curve becomes filled.
    baseline_capacity: u32,
    /// Fill params + bind group (shares the points buffer at binding 1).
    fill_params: wgpu::Buffer,
    fill_bind_group: wgpu::BindGroup,
    /// Set by [`Self::prepare_fill`] while the fill needs a parity mask.
    fill_mask: Option<FillMask>,
    /// Error-bar segment endpoints (binding 1 of the error-bar layout), two per
    /// segment; holds the built segments when the curve has error bars, else a
    /// 1-element placeholder.
    errorbar_segs: wgpu::Buffer,
    /// Number of error-bar *segments* currently in `errorbar_segs` (each is two
    /// endpoint entries → `6` draw vertices); `0` when the curve has no error
    /// bars, which skips the draw.
    errorbar_count: u32,
    /// Endpoint *entries* the `errorbar_segs` buffer can hold (`2 ×` the segment
    /// capacity); `0` for the placeholder, forcing a realloc when the curve
    /// gains error bars.
    errorbar_capacity: u32,
    /// Error-bar params + bind group.
    errorbar_params: wgpu::Buffer,
    errorbar_bind_group: wgpu::BindGroup,
    /// Line color as uploaded (premultiplied, encoded per [`gpu_color`]).
    color: [f32; 4],
    /// Line stroke style (selects the dash pattern; [`LineStyle::None`] skips
    /// the line entirely).
    line_style: LineStyle,
    /// Dashed-gap fill color (encoded like `color`), or `None` to leave gaps
    /// transparent.
    gap_color: Option<[f32; 4]>,
    /// The pipeline's target encoding, copied at creation so an in-place
    /// [`Self::update`] encodes new colors the same way.
    srgb_target: bool,
    /// Line width in physical pixels.
    width: f32,
    /// Marker symbol, or `None` for a line only.
    symbol: Option<Symbol>,
    /// Marker size (full extent) in physical pixels.
    marker_size: f32,
    /// Which Y axis this curve is bound to; selects the per-frame ortho matrix.
    pub(crate) y_axis: YAxis,
    /// Full-resolution source kept on the CPU so the curve can be re-decimated
    /// for the current view without a fresh upload from the caller.
    src_x: Vec<f64>,
    src_y: Vec<f64>,
    /// Source vertex count (the un-decimated length).
    full_count: u32,
    /// Whether `src_x` is monotonically non-decreasing. Decimation reorders by
    /// x within each column, so it is only valid (lossless-looking) for sorted
    /// x; otherwise the curve is always drawn at full resolution.
    monotonic_x: bool,
    /// The `(x_min bits, x_max bits, columns)` the buffer was last decimated
    /// for, or `None` when the buffer currently holds the full source. Lets
    /// [`Self::ensure_decimated`] skip work when the view is unchanged.
    decimate_key: Option<(u64, u64, u32)>,
    /// Fill baseline, error-bar and precision sources, kept so the vertices
    /// can be rebuilt when the axis scale changes.
    src_baseline: Baseline,
    src_x_error: Option<ErrorBars>,
    src_y_error: Option<ErrorBars>,
    precision: DataPrecision,
    /// The render frame every buffer is relative to ([`Geometry::origin`]);
    /// the ortho matrix is composed with it, so vertices and matrix agree.
    origin: DataOffset,
    /// The full source's vertices as uploaded, which a decimated envelope is
    /// gathered from and dash arc length is measured on.
    stored: Vec<[f32; 2]>,
    /// The `axis_scale` the buffers were last built for.
    axis_scale: [Scale; 2],
}

/// The `(ortho, viewport_px)` a curve's dash arc length was last computed for;
/// an unchanged value means the arc length can be reused.
type ArclenKey = (OrthoMatrix, [f32; 2]);

/// [`build_geometry`] for a caller's curve.
fn curve_geometry(curve: &CurveData, axis_scale: [Scale; 2]) -> Geometry {
    let data = CurvePickData {
        x: &curve.x,
        y: &curve.y,
        x_error: curve.x_error.as_ref(),
        y_error: curve.y_error.as_ref(),
        precision: &curve.precision,
    };
    build_geometry(&data, curve.fill, &curve.baseline, axis_scale)
}

/// Whether `xs` is monotonically non-decreasing.
fn is_monotonic(xs: &[f64]) -> bool {
    xs.windows(2).all(|w| w[0] <= w[1])
}

/// Encode an sRGB `Color32` as the premultiplied RGBA the curve shaders write
/// straight to the render target, in that target's own encoding.
///
/// The shaders do no colour conversion: the fragment value is stored as-is
/// and alpha-blended by the target. An sRGB target (`*Srgb` formats) expects
/// linear values and encodes them on store, so the colour is linearised like
/// `egui::Rgba::from` does. A non-sRGB target stores the value verbatim and the
/// display reads it as sRGB, so the colour's own gamma bytes are what must be
/// written — egui-wgpu picks such a target for its swapchain and gamma-encodes
/// in its own shader for the same reason. Writing linear values there made
/// every curve darker than its `Color32` (and than the egui-drawn legend
/// swatch for it): `#4f9bff` showed as `(20, 84, 255)`.
pub(crate) fn gpu_color(c: Color32, srgb_target: bool) -> [f32; 4] {
    if srgb_target {
        egui::Rgba::from(c).to_array()
    } else {
        c.to_array().map(|v| f32::from(v) / 255.0)
    }
}

/// Pack sRGB colors into the premultiplied RGBA the shader blends with,
/// encoded for the target like the single-color path ([`gpu_color`]).
fn pack_colors(colors: &[Color32], srgb_target: bool) -> Vec<[f32; 4]> {
    colors.iter().map(|&c| gpu_color(c, srgb_target)).collect()
}

/// Project one stored vertex to the shader's pixel space — NDC (`ortho *
/// point`, perspective divide) scaled by half the viewport. Mirrors `to_ndc` in
/// `curve.wgsl` (column-major matrix) so CPU dash arc length matches the
/// geometry the GPU rasterizes. The origin is the data-area center, but only
/// distances between points are used, so the offset cancels.
fn project_px(point: [f32; 2], ortho: &[[f32; 4]; 4], half_vp: [f32; 2]) -> [f32; 2] {
    let [sx, sy] = point;
    let cx = ortho[0][0] * sx + ortho[1][0] * sy + ortho[3][0];
    let cy = ortho[0][1] * sx + ortho[1][1] * sy + ortho[3][1];
    let cw = ortho[0][3] * sx + ortho[1][3] * sy + ortho[3][3];
    [cx / cw * half_vp[0], cy / cw * half_vp[1]]
}

/// Cumulative pixel arc length along the polyline of stored vertices drawn
/// through `ortho`: entry `i` is the summed pixel distance from vertex 0 to
/// vertex `i` (so entry 0 is 0). Used as the dash parameter so dashes have a
/// uniform on-screen period regardless of how the data is sampled or zoomed.
fn cumulative_arclen(
    positions: &[[f32; 2]],
    ortho: &[[f32; 4]; 4],
    viewport_px: [f32; 2],
) -> Vec<f32> {
    let half_vp = [viewport_px[0] * 0.5, viewport_px[1] * 0.5];
    let mut out = Vec::with_capacity(positions.len());
    let mut acc = 0.0f32;
    let mut prev: Option<[f32; 2]> = None;
    for &point in positions {
        // silx distancesFromArrays: a non-finite point ends the sub-line and the
        // distance restarts at 0 after it.
        if !(point[0].is_finite() && point[1].is_finite()) {
            out.push(f32::NAN);
            acc = 0.0;
            prev = None;
            continue;
        }
        let p = project_px(point, ortho, half_vp);
        if let Some(q) = prev {
            let (dx, dy) = (p[0] - q[0], p[1] - q[1]);
            acc += (dx * dx + dy * dy).sqrt();
        }
        out.push(acc);
        prev = Some(p);
    }
    out
}

/// Error-bar line width, in points (silx `GLLines2D` default `width=1`).
const ERRORBAR_WIDTH_PT: f32 = 1.0;
/// Error-bar cap marker size, in points (silx `Points2D` default `size=7`).
const ERRORBAR_CAP_SIZE_PT: f32 = 7.0;

/// Framebuffer pixels per silx point: `1 / 72 * dpi * pixels_per_point`.
fn points_to_device_px(points: f32, dpi: f32, pixels_per_point: f32) -> f32 {
    points_to_px(points, dpi) * pixels_per_point
}

/// The width a silx GL_LINE_SMOOTH line of `width_px` is drawn at: silx only
/// requests the smoothing (GLPlotCurve.py:457,490); by raw-GL measurement the
/// reference driver (NVIDIA 620.70.06) rounds to 0.125 px, at least 0.5. Its
/// 10 px upper limit is that driver's alone and is not applied.
fn gl_smooth_line_width(width_px: f32) -> f32 {
    ((width_px * 8.0).round() / 8.0).max(0.5)
}

/// Half length of an error-bar cap in framebuffer pixels: silx draws the cap as
/// a V_LINE/H_LINE marker, whose size rounds to the nearest odd integer
/// (GLPlotCurve.py:906).
fn errorbar_cap_half_px(dpi: f32, pixels_per_point: f32) -> f32 {
    let size = points_to_device_px(ERRORBAR_CAP_SIZE_PT, dpi, pixels_per_point);
    ((size / 2.0).floor() * 2.0 + 1.0) / 2.0
}

/// Build the error-bar line segments as pairs of vertices, each vertex
/// `[anchor_x, anchor_y, cap_x, cap_y]`: the shader maps the anchor through
/// the transform and then adds `cap * cap_half_px`, so caps keep a fixed pixel
/// size at any zoom. `cap` is a unit direction (-1, 0 or 1). Each point
/// contributes a bar plus two end caps per active error axis. The ends are
/// silx's (`_ErrorBars._buildVertices`, GLPlotCurve.py:1022-1063): the stored
/// vertex plus or minus its scaled extent in float32, then moved into the
/// render frame by `rebase`. The result is transform-independent, so it is
/// built once per upload and axis scale, not per frame.
fn build_errorbar_segments(
    stored: &StoredCurve,
    rebase: impl Fn(f32, f32) -> [f32; 2],
) -> Vec<[f32; 4]> {
    let cap = 1.0;
    let mut segs = Vec::new();
    let mut push = |[ax, ay]: [f32; 2], [bx, by]: [f32; 2], a_cap: [f32; 2], b_cap: [f32; 2]| {
        segs.push([ax, ay, a_cap[0], a_cap[1]]);
        segs.push([bx, by, b_cap[0], b_cap[1]]);
    };
    for (i, (&x, &y)) in stored.xs.iter().zip(stored.ys.iter()).enumerate() {
        if let Some(e) = &stored.y_errors {
            let (minus, plus) = e[i];
            let (bot, top) = (rebase(x, y - minus), rebase(x, y + plus));
            // Vertical bar, then horizontal caps at each end.
            push(bot, top, [0.0; 2], [0.0; 2]);
            push(bot, bot, [-cap, 0.0], [cap, 0.0]);
            push(top, top, [-cap, 0.0], [cap, 0.0]);
        }
        if let Some(e) = &stored.x_errors {
            let (minus, plus) = e[i];
            let (left, right) = (rebase(x - minus, y), rebase(x + plus, y));
            // Horizontal bar, then vertical caps at each end.
            push(left, right, [0.0; 2], [0.0; 2]);
            push(left, left, [0.0, -cap], [0.0, cap]);
            push(right, right, [0.0, -cap], [0.0, cap]);
        }
    }
    segs
}

/// The vertex data a curve uploads, all relative to [`Self::origin`].
struct Geometry {
    /// The render frame: the scaled data minimum, error bars included. The
    /// ortho matrix is composed with it, so vertices near it stay exact in
    /// float32 whatever the data's magnitude.
    origin: DataOffset,
    positions: Vec<[f32; 2]>,
    /// Fill baseline y per vertex; empty unless filled.
    baseline: Vec<f32>,
    segs: Vec<[f32; 4]>,
}

/// The vertices silx's OpenGL backend stores for a curve on `axis_scale`
/// ([`StoredCurve`]: scaled on the CPU in the data's float width, offset by
/// the scaled minimum when float64, in float32), moved into the render frame.
/// For float64 data the render frame is silx's offset, so the vertices are
/// silx's bit for bit; float32 data, which silx stores unoffset, are moved
/// onto the scaled minimum so the float32 matrix does not lose them.
fn build_geometry(
    data: &CurvePickData,
    fill: bool,
    baseline: &Baseline,
    axis_scale: [Scale; 2],
) -> Geometry {
    let stored = StoredCurve::new(data, axis_scale);
    let origin = DataOffset::new(stored.x_bounds.0, stored.y_bounds.0);
    let shift = [origin.x - stored.offset.x, origin.y - stored.offset.y];
    let rebase = |x: f32, y: f32| {
        [
            (f64::from(x) - shift[0]) as f32,
            (f64::from(y) - shift[1]) as f32,
        ]
    };
    Geometry {
        origin,
        positions: stored
            .xs
            .iter()
            .zip(stored.ys.iter())
            .map(|(&x, &y)| rebase(x, y))
            .collect(),
        baseline: if fill {
            baseline
                .values(stored.ys.len(), axis_scale[1], stored.offset.y)
                .into_iter()
                .map(|b| (f64::from(b) - shift[1]) as f32)
                .collect()
        } else {
            Vec::new()
        },
        segs: build_errorbar_segments(&stored, rebase),
    }
}

impl GpuCurve {
    /// Upload `curve`'s vertices and build its params + bind group.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &CurvePipeline,
        curve: &CurveData,
    ) -> Self {
        let geometry = curve_geometry(curve, [Scale::Linear; 2]);
        let positions = geometry.positions;

        // max(1) keeps a zero-point curve from creating a zero-size buffer (also
        // satisfies the storage binding's nonzero min size); the draw is still
        // skipped (count < 2) so nothing is rendered.
        let capacity = positions.len().max(1) as u32;
        let points = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve points"),
            size: (capacity as usize * std::mem::size_of::<[f32; 2]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !positions.is_empty() {
            queue.write_buffer(&points, 0, bytemuck::cast_slice(&positions));
        }

        // Per-vertex color buffer. Sized to `capacity` (so in-place updates fit)
        // when the curve carries colors, else a 1-element placeholder that the
        // shader never samples (`use_vertex_color` stays 0).
        let vertex_color = curve.colors.is_some();
        let colors_capacity = if vertex_color { capacity } else { 0 };
        let vcolors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve colors"),
            size: (colors_capacity.max(1) as usize * std::mem::size_of::<[f32; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if let Some(colors) = &curve.colors {
            let packed = pack_colors(colors, pipeline.srgb_target);
            if !packed.is_empty() {
                queue.write_buffer(&vcolors, 0, bytemuck::cast_slice(&packed));
            }
        }

        // Arc-length buffer for dashing. Sized to `capacity` (dashed curves
        // never decimate, so `count == capacity`) when the curve is dashed at
        // creation, else a 1-element placeholder. Filled per-frame by
        // `ensure_arclen` once the transform is known.
        let dashed = curve.line_style.is_dashed();
        let arclen_capacity = if dashed { capacity } else { 0 };
        let arclen = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve arclen"),
            size: (arclen_capacity.max(1) as usize * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve params"),
            size: std::mem::size_of::<CurveParams>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot curve bg"),
            layout: &pipeline.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: points.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: vcolors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: arclen.as_entire_binding(),
                },
            ],
        });

        // Marker params + bind group: same layout, sharing the points buffer.
        let marker_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot marker params"),
            size: std::mem::size_of::<MarkerParams>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let marker_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot marker bg"),
            layout: &pipeline.marker_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: marker_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: points.as_entire_binding(),
                },
                // Shares the curve's per-vertex color buffer: silx draws the
                // scatter cloud with one colormap RGBA per point, the same data
                // the line pipeline reads at binding 2.
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: vcolors.as_entire_binding(),
                },
            ],
        });

        // Baseline buffer for fill. Sized to `capacity` (filled curves never
        // decimate, so `count == capacity`) when the curve is filled at
        // creation, else a 1-element placeholder.
        let baseline_capacity = if curve.fill { capacity } else { 0 };
        let baseline_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve baseline"),
            size: (baseline_capacity.max(1) as usize * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !geometry.baseline.is_empty() {
            queue.write_buffer(&baseline_buf, 0, bytemuck::cast_slice(&geometry.baseline));
        }
        let fill_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot fill params"),
            size: std::mem::size_of::<FillParams>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fill_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot fill bg"),
            layout: &pipeline.fill_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fill_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: points.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: baseline_buf.as_entire_binding(),
                },
            ],
        });

        // Error-bar segment buffer. Built from the active x/y errors; sized to
        // the built entry count (error-barred curves are not decimated by their
        // segment buffer) or a 1-element placeholder when there are no errors.
        let segs = geometry.segs;
        let errorbar_capacity = segs.len() as u32;
        let errorbar_count = (segs.len() / 2) as u32;
        let errorbar_segs = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot curve errorbar segs"),
            size: (errorbar_capacity.max(1) as usize * std::mem::size_of::<[f32; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !segs.is_empty() {
            queue.write_buffer(&errorbar_segs, 0, bytemuck::cast_slice(&segs));
        }
        let errorbar_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rsplot errorbar params"),
            size: std::mem::size_of::<ErrorBarParams>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let errorbar_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot errorbar bg"),
            layout: &pipeline.errorbar_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: errorbar_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: errorbar_segs.as_entire_binding(),
                },
            ],
        });

        // sRGB Color32 -> premultiplied RGBA in the target's encoding.
        let srgb_target = pipeline.srgb_target;
        let color = gpu_color(curve.color, srgb_target);

        let gpu = Self {
            points,
            count: positions.len() as u32,
            capacity,
            params,
            bind_group,
            vcolors,
            colors_capacity,
            vertex_color,
            arclen,
            arclen_capacity,
            arclen_key: None,
            marker_params,
            marker_bind_group,
            fill: curve.fill,
            baseline_buf,
            baseline_capacity,
            fill_params,
            fill_bind_group,
            fill_mask: None,
            errorbar_segs,
            errorbar_count,
            errorbar_capacity,
            errorbar_params,
            errorbar_bind_group,
            color,
            line_style: curve.line_style.clone(),
            gap_color: curve.gap_color.map(|c| gpu_color(c, srgb_target)),
            srgb_target,
            width: curve.width,
            symbol: curve.symbol,
            marker_size: curve.marker_size,
            y_axis: curve.y_axis,
            monotonic_x: is_monotonic(&curve.x),
            full_count: positions.len() as u32,
            src_x: curve.x.clone(),
            src_y: curve.y.clone(),
            decimate_key: None,
            src_baseline: curve.baseline.clone(),
            src_x_error: curve.x_error.clone(),
            src_y_error: curve.y_error.clone(),
            precision: curve.precision.clone(),
            origin: geometry.origin,
            stored: positions,
            axis_scale: [Scale::Linear; 2],
        };
        // Seed the params blocks; the per-frame transform, viewport and
        // data foreground overwrite them.
        gpu.write_uniforms(
            queue,
            IDENTITY,
            [1.0, 1.0],
            DEFAULT_DOTS_PER_INCH,
            1.0,
            Color32::BLACK,
        );
        gpu
    }

    /// Re-upload `curve`'s vertices into the existing buffer in place (dirty
    /// update), reusing all GPU resources. Returns `false` if the new vertex
    /// count exceeds the allocated [`Self::capacity`], in which case the caller
    /// must reallocate (build a fresh [`GpuCurve`]).
    pub(crate) fn update(&mut self, queue: &wgpu::Queue, curve: &CurveData) -> bool {
        assert_eq!(
            curve.x.len(),
            curve.y.len(),
            "x and y must have equal length"
        );
        if curve.x.len() as u32 > self.capacity {
            return false;
        }
        // Per-vertex colors must fit the existing color buffer; if the curve
        // gained colors (or grew past the buffer), force a fresh allocation.
        if let Some(colors) = &curve.colors {
            assert_eq!(
                colors.len(),
                curve.x.len(),
                "colors must have one entry per vertex"
            );
            if colors.len() as u32 > self.colors_capacity {
                return false;
            }
        }
        // A dashed curve needs an arc-length entry per vertex; if it became
        // dashed (or grew past the buffer), force a fresh allocation.
        if curve.line_style.is_dashed() && curve.x.len() as u32 > self.arclen_capacity {
            return false;
        }
        // A filled curve needs a baseline entry per vertex; if it became filled
        // (or grew past the buffer), force a fresh allocation.
        if curve.fill {
            if let Baseline::PerPoint(vs) = &curve.baseline {
                assert_eq!(
                    vs.len(),
                    curve.x.len(),
                    "per-point baseline must have one entry per vertex"
                );
            }
            if curve.x.len() as u32 > self.baseline_capacity {
                return false;
            }
        }
        // Error bars need two endpoint entries per segment; if the curve gained
        // error bars (or grew/added an axis past the buffer), force a fresh
        // allocation. `check_len` validates per-point/asymmetric array lengths.
        if let Some(e) = &curve.x_error {
            e.check_len(curve.x.len());
        }
        if let Some(e) = &curve.y_error {
            e.check_len(curve.y.len());
        }
        let Geometry {
            origin,
            positions,
            baseline,
            segs,
        } = curve_geometry(curve, self.axis_scale);
        if segs.len() as u32 > self.errorbar_capacity {
            return false;
        }
        self.origin = origin;
        self.src_baseline = curve.baseline.clone();
        self.src_x_error = curve.x_error.clone();
        self.src_y_error = curve.y_error.clone();
        self.precision = curve.precision.clone();
        if !positions.is_empty() {
            queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&positions));
        }
        self.count = positions.len() as u32;
        self.vertex_color = curve.colors.is_some();
        if let Some(colors) = &curve.colors {
            let packed = pack_colors(colors, self.srgb_target);
            if !packed.is_empty() {
                queue.write_buffer(&self.vcolors, 0, bytemuck::cast_slice(&packed));
            }
        }
        self.fill = curve.fill;
        if !baseline.is_empty() {
            queue.write_buffer(&self.baseline_buf, 0, bytemuck::cast_slice(&baseline));
        }
        self.errorbar_count = (segs.len() / 2) as u32;
        if !segs.is_empty() {
            queue.write_buffer(&self.errorbar_segs, 0, bytemuck::cast_slice(&segs));
        }
        self.color = gpu_color(curve.color, self.srgb_target);
        self.line_style = curve.line_style.clone();
        self.gap_color = curve.gap_color.map(|c| gpu_color(c, self.srgb_target));
        self.width = curve.width;
        self.symbol = curve.symbol;
        self.marker_size = curve.marker_size;
        self.y_axis = curve.y_axis;
        // The buffer now holds the new full source; force a re-decimation and a
        // re-computation of the dash arc length for the current view next frame.
        self.src_x = curve.x.clone();
        self.src_y = curve.y.clone();
        self.full_count = positions.len() as u32;
        self.stored = positions;
        self.monotonic_x = is_monotonic(&curve.x);
        self.decimate_key = None;
        self.arclen_key = None;
        true
    }

    /// Rebuild every vertex buffer when `axis_scale` changes: the vertices
    /// are scaled on the CPU, as silx does. Must run each frame before
    /// [`Self::ensure_decimated`] and [`Self::write_uniforms`].
    pub(crate) fn sync_axis_scale(&mut self, queue: &wgpu::Queue, axis_scale: [Scale; 2]) {
        if axis_scale == self.axis_scale {
            return;
        }
        self.axis_scale = axis_scale;
        let data = CurvePickData {
            x: &self.src_x,
            y: &self.src_y,
            x_error: self.src_x_error.as_ref(),
            y_error: self.src_y_error.as_ref(),
            precision: &self.precision,
        };
        let g = build_geometry(&data, self.fill, &self.src_baseline, axis_scale);
        if !g.positions.is_empty() {
            queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&g.positions));
        }
        if !g.baseline.is_empty() {
            queue.write_buffer(&self.baseline_buf, 0, bytemuck::cast_slice(&g.baseline));
        }
        if !g.segs.is_empty() {
            queue.write_buffer(&self.errorbar_segs, 0, bytemuck::cast_slice(&g.segs));
        }
        self.origin = g.origin;
        self.stored = g.positions;
        self.count = self.full_count;
        self.decimate_key = None;
        self.arclen_key = None;
    }

    /// Ensure the buffer holds the right vertices for the current view: a
    /// per-pixel-column min/max envelope when the curve has many more points
    /// than `columns`, or the full source otherwise.
    ///
    /// `x_min`/`x_max` is the visible data-x window and `columns` is the data
    /// area width in pixels (or `0` to disable, e.g. on a log x-axis where
    /// equal data-x bins are not equal pixel columns). Decimation is skipped
    /// for markered curves (every vertex must keep its marker) and for
    /// non-monotonic x. The result is cached by `(x_min, x_max, columns)`, so a
    /// steady view does no work after the first frame (`doc/design.md` §13 D1).
    pub(crate) fn ensure_decimated(
        &mut self,
        queue: &wgpu::Queue,
        x_min: f64,
        x_max: f64,
        columns: u32,
    ) {
        // Decimate only when it strictly reduces the count and the envelope is
        // valid; `2 * bins + 2` is the most points a decimation can emit, so
        // requiring more sources than that guarantees a reduction that fits.
        // Per-vertex color, dashing, and fill are excluded: the min/max envelope
        // drops and reorders vertices, which would unalign per-vertex colors,
        // break the cross-segment dash phase, and unalign the fill baseline.
        let bins = decimation_bins(columns);
        let beneficial = self.symbol.is_none()
            && !self.vertex_color
            && !self.fill
            && !self.line_style.is_dashed()
            && self.monotonic_x
            && columns > 0
            && self.full_count as u64 > 2 * bins as u64 + 2;

        if !beneficial {
            // Restore the full source if a previous view had decimated it.
            if self.decimate_key.is_some() {
                if !self.stored.is_empty() {
                    queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&self.stored));
                }
                self.count = self.full_count;
                self.decimate_key = None;
            }
            return;
        }

        let key = (x_min.to_bits(), x_max.to_bits(), columns);
        if self.decimate_key == Some(key) {
            return; // view unchanged since the last decimation
        }

        let positions: Vec<[f32; 2]> =
            min_max_decimate_indices(&self.src_x, &self.src_y, x_min, x_max, bins)
                .into_iter()
                .map(|i| self.stored[i])
                .collect();
        if !positions.is_empty() {
            queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&positions));
        }
        self.count = positions.len() as u32;
        self.decimate_key = Some(key);
    }

    /// Recompute the per-vertex cumulative pixel arc length for the current
    /// transform and upload it, when the curve is dashed and the view changed.
    /// A no-op for solid lines (arc length is unused) and for an unchanged view.
    /// Must run before [`Self::write_uniforms`] each frame, like
    /// [`Self::ensure_decimated`] (`doc/design.md` §13 D1).
    pub(crate) fn ensure_arclen(
        &mut self,
        queue: &wgpu::Queue,
        ortho: OrthoMatrix,
        viewport_px: [f32; 2],
    ) {
        if !self.line_style.is_dashed() {
            return; // solid line: arc length is never sampled
        }
        let key = (ortho, viewport_px);
        if self.arclen_key == Some(key) {
            return; // view unchanged since the last computation
        }
        // Dashed curves never decimate, so the drawn points are the full source.
        let lens = cumulative_arclen(&self.stored, &self.origin.compose(&ortho), viewport_px);
        if !lens.is_empty() {
            queue.write_buffer(&self.arclen, 0, bytemuck::cast_slice(&lens));
        }
        self.arclen_key = Some(key);
    }

    /// Update the per-frame scaled-data->NDC transform and data-area pixel
    /// size (re-stamping the color, width, and dash pattern too).
    /// `viewport_px` is the data area in physical pixels, used to keep the
    /// line width uniform in pixel space; point sizes convert at `dpi`.
    pub(crate) fn write_uniforms(
        &self,
        queue: &wgpu::Queue,
        ortho: OrthoMatrix,
        viewport_px: [f32; 2],
        dpi: f32,
        pixels_per_point: f32,
        data_foreground: Color32,
    ) {
        let ortho = self.origin.compose(&ortho);
        let width_px = points_to_device_px(self.width, dpi, pixels_per_point);
        let (dash_cum, dash_offset) = self
            .line_style
            .dash_spec(width_px)
            .unwrap_or(([0.0; 4], 0.0));
        let params = CurveParams {
            ortho,
            color: self.color,
            gap_color: self.gap_color.unwrap_or([0.0; 4]),
            dash_cum,
            viewport_px,
            half_width_px: 0.5 * gl_smooth_line_width(width_px),
            use_vertex_color: if self.vertex_color { 1.0 } else { 0.0 },
            dash_offset,
            use_gap_color: if self.gap_color.is_some() { 1.0 } else { 0.0 },
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        // Marker params share the same transform/viewport; symbol code is the
        // sentinel `0` (unused) when no marker is set. The drawn size honors the
        // silx per-symbol overrides (pixel = 1px, point shrinks, strokes round to
        // odd) via `render_size_px`.
        let render_size = self
            .symbol
            .map_or(self.marker_size * pixels_per_point, |s| {
                s.render_size_px(self.marker_size, dpi, pixels_per_point)
            });
        let marker = MarkerParams {
            ortho,
            color: self.color,
            viewport_px,
            half_size_px: 0.5 * render_size,
            symbol: self.symbol.map_or(0, Symbol::code),
            // Per-point marker color when the curve carries per-vertex colors
            // (silx scatter cloud), shared with the line pipeline's flag.
            use_vertex_color: if self.vertex_color { 1.0 } else { 0.0 },
            tie_shift_px: GL_TIE_SHIFT as f32,
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.marker_params, 0, bytemuck::bytes_of(&marker));

        // Fill params share the transform; the fill takes the curve color.
        let fill = FillParams {
            ortho,
            color: self.color,
        };
        queue.write_buffer(&self.fill_params, 0, bytemuck::bytes_of(&fill));

        // Error-bar params share the transform; bars take no colour of their
        // own (silx builds `_ErrorBars` without one, GLPlotCurve.py:979, 1237,
        // and draws them black on its white plot): the plot's data foreground,
        // at a fixed pixel width.
        let errorbar = ErrorBarParams {
            ortho,
            color: gpu_color(data_foreground, self.srgb_target),
            viewport_px,
            half_width_px: 0.5
                * gl_smooth_line_width(points_to_device_px(
                    ERRORBAR_WIDTH_PT,
                    dpi,
                    pixels_per_point,
                )),
            cap_half_px: errorbar_cap_half_px(dpi, pixels_per_point),
        };
        queue.write_buffer(&self.errorbar_params, 0, bytemuck::bytes_of(&errorbar));
    }

    /// Draw the parity mask of a fill that can cover a pixel twice, at the data
    /// area's `size` in physical pixels. Segments with non-decreasing x cannot,
    /// so such a curve (and an unfilled one) holds no mask. Must run after
    /// [`Self::write_uniforms`] and before [`Self::draw_fill`].
    pub(crate) fn prepare_fill(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &CurvePipeline,
        size: [u32; 2],
    ) {
        if !self.fill || self.monotonic_x || self.count < 2 || size.contains(&0) {
            self.fill_mask = None;
            return;
        }
        let mask = match self.fill_mask.take() {
            Some(mask) if mask.size == size => mask,
            _ => FillMask::new(device, pipeline, &self.fill_params, size),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rsplot fill mask pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &mask.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline.fill_parity_pipeline);
        pass.set_bind_group(0, &self.fill_bind_group, &[]);
        pass.draw(0..6 * (self.count - 1), 0..1);
        drop(pass);
        self.fill_mask = Some(mask);
    }

    /// Draw the fill band between the curve and its baseline, if filled. A no-op
    /// when fill is off or there is fewer than one segment. Drawn before the
    /// line so the stroke sits on top of its own fill.
    pub(crate) fn draw_fill(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        pipeline: &CurvePipeline,
    ) {
        if !self.fill || self.count < 2 {
            return;
        }
        if let Some(mask) = &self.fill_mask {
            render_pass.set_pipeline(&pipeline.fill_composite_pipeline);
            render_pass.set_bind_group(0, &mask.composite, &[]);
            render_pass.draw(0..3, 0..1);
            return;
        }
        // 6 vertices (two triangles) per segment; segment count = points - 1.
        let vertices = 6 * (self.count - 1);
        render_pass.set_pipeline(&pipeline.fill_pipeline);
        render_pass.set_bind_group(0, &self.fill_bind_group, &[]);
        render_pass.draw(0..vertices, 0..1);
    }

    /// Draw the error bars (bar + end caps per point), if any. A no-op when the
    /// curve has no error bars. Drawn after the fill and before the line so the
    /// stroke and markers sit on top of the bars.
    pub(crate) fn draw_errorbars(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        pipeline: &CurvePipeline,
    ) {
        if self.errorbar_count == 0 {
            return;
        }
        // 6 vertices (two triangles) per segment.
        let vertices = 6 * self.errorbar_count;
        render_pass.set_pipeline(&pipeline.errorbar_pipeline);
        render_pass.set_bind_group(0, &self.errorbar_bind_group, &[]);
        render_pass.draw(0..vertices, 0..1);
    }

    /// Draw the polyline (thick-line quads). A no-op below two points or when
    /// the line style draws no line ([`LineStyle::None`] — markers only).
    pub(crate) fn draw(&self, render_pass: &mut wgpu::RenderPass<'_>, pipeline: &CurvePipeline) {
        // Need at least two points (one segment) to draw anything.
        if self.count < 2 || !self.line_style.draws_line() {
            return;
        }
        // 6 vertices (two triangles) per segment; segment count = points - 1.
        let vertices = 6 * (self.count - 1);
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &self.bind_group, &[]);
        render_pass.draw(0..vertices, 0..1);
    }

    /// Draw a marker at each point, if this curve has a symbol. A no-op when no
    /// symbol is set or there are no points.
    pub(crate) fn draw_markers(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        pipeline: &CurvePipeline,
    ) {
        if self.symbol.is_none() || self.count == 0 {
            return;
        }
        // One quad (6 vertices) per point.
        let vertices = 6 * self.count;
        render_pass.set_pipeline(&pipeline.marker_pipeline);
        render_pass.set_bind_group(0, &self.marker_bind_group, &[]);
        render_pass.draw(0..vertices, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Source-over of one fragment on one channel, from the blend factors.
    fn blend_channel(state: wgpu::BlendState, src: f32, src_a: f32, dst: f32) -> f32 {
        let f = |factor: wgpu::BlendFactor| match factor {
            wgpu::BlendFactor::One => 1.0,
            wgpu::BlendFactor::SrcAlpha => src_a,
            wgpu::BlendFactor::OneMinusSrcAlpha => 1.0 - src_a,
            other => panic!("unexpected factor {other:?}"),
        };
        src * f(state.color.src_factor) + dst * f(state.color.dst_factor)
    }

    #[test]
    fn decimation_keeps_sub_pixel_strokes() {
        // With the opt-in decimation on (off by default). silx draws every
        // vertex, so a dense curve is a pile of strokes at
        // different sub-pixel x. One min/max stroke per pixel column leaves
        // gaps between them; the bins must be finer than a pixel.
        assert!(decimation_bins(480) > 480);
    }

    #[test]
    fn curve_edge_fragment_blends_to_linear_coverage() {
        // curve.wgsl emits `color * aa` (premultiplied). A
        // half-covered white pixel over black must come out 0.5, not 0.25
        // (silx GL blends source-over with premultiplied coverage).
        let out = blend_channel(SHADER_PREMULTIPLIED_BLEND, 1.0 * 0.5, 0.5, 0.0);
        assert_eq!(out, 0.5);
    }

    #[test]
    fn symbol_codes_match_shader_switch() {
        // These must stay in sync with the `switch` cases in markers.wgsl.
        assert_eq!(Symbol::Circle.code(), 0);
        assert_eq!(Symbol::Square.code(), 1);
        assert_eq!(Symbol::Cross.code(), 2);
        assert_eq!(Symbol::Plus.code(), 3);
        assert_eq!(Symbol::Triangle.code(), 4);
        assert_eq!(Symbol::Diamond.code(), 5);
        assert_eq!(Symbol::Point.code(), 6);
        assert_eq!(Symbol::Pixel.code(), 7);
        assert_eq!(Symbol::VerticalLine.code(), 8);
        assert_eq!(Symbol::HorizontalLine.code(), 9);
        assert_eq!(Symbol::TickLeft.code(), 10);
        assert_eq!(Symbol::TickRight.code(), 11);
        assert_eq!(Symbol::TickUp.code(), 12);
        assert_eq!(Symbol::TickDown.code(), 13);
        assert_eq!(Symbol::CaretLeft.code(), 14);
        assert_eq!(Symbol::CaretRight.code(), 15);
        assert_eq!(Symbol::CaretUp.code(), 16);
        assert_eq!(Symbol::CaretDown.code(), 17);
        assert_eq!(Symbol::Heart.code(), 18);
    }

    #[test]
    fn curve_data_defaults_and_builders() {
        let c = CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::WHITE);
        assert_eq!(c.width, 1.0);
        assert_eq!(c.symbol, None);
        assert_eq!(c.marker_size, 6.0);
        assert_eq!(c.y_axis, YAxis::Left);
        assert_eq!(c.colors, None);

        let c = c
            .with_width(-3.0) // clamped to 0
            .with_symbol(Symbol::Plus)
            .with_marker_size(-1.0) // clamped to 0
            .with_y_axis(YAxis::Right);
        assert_eq!(c.width, 0.0);
        assert_eq!(c.symbol, Some(Symbol::Plus));
        assert_eq!(c.marker_size, 0.0);
        assert_eq!(c.y_axis, YAxis::Right);
    }

    #[test]
    fn with_colors_sets_per_vertex_colors() {
        let c = CurveData::new(vec![0.0, 1.0, 2.0], vec![0.0, 1.0, 0.0], Color32::WHITE)
            .with_colors(vec![Color32::RED, Color32::GREEN, Color32::BLUE]);
        assert_eq!(
            c.colors,
            Some(vec![Color32::RED, Color32::GREEN, Color32::BLUE])
        );
    }

    #[test]
    #[should_panic(expected = "colors must have one entry per vertex")]
    fn with_colors_rejects_length_mismatch() {
        CurveData::new(vec![0.0, 1.0, 2.0], vec![0.0, 1.0, 0.0], Color32::WHITE)
            .with_colors(vec![Color32::RED, Color32::GREEN]);
    }

    #[test]
    fn marker_params_size_unchanged() {
        // `use_vertex_color` consumed a former `_pad` slot, so the block size
        // must stay 112 bytes (the value the WGSL `Params` struct is laid out
        // for: mat4 @0, vec4 @64, vec2 @80, vec2 @88, f32 @96, u32 @100,
        // f32 @104, padded to 112 — the same under the uniform and storage
        // layout rules, as the block has no arrays or vec3). A size change here
        // silently desyncs the CPU block from the shader's offsets — fail
        // loudly instead.
        assert_eq!(std::mem::size_of::<MarkerParams>(), 112);
        // The block must be 16-byte aligned (the mat4 governs it).
        assert_eq!(std::mem::size_of::<MarkerParams>() % 16, 0);
    }

    #[test]
    fn gpu_color_keeps_gamma_bytes_for_non_srgb_target() {
        // A non-sRGB target stores the value verbatim, so the colour's own
        // (premultiplied) sRGB bytes go in; an sRGB target linearises on store,
        // so the linear value does.
        let c = Color32::from_rgb(0x4f, 0x9b, 0xff);
        assert_eq!(gpu_color(c, false), [79.0 / 255.0, 155.0 / 255.0, 1.0, 1.0]);
        assert_eq!(gpu_color(c, true), egui::Rgba::from(c).to_array());
        // Alpha is never gamma-encoded; the colour channels stay premultiplied.
        let t = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
        assert_eq!(gpu_color(t, false)[3], 128.0 / 255.0);
        assert_eq!(gpu_color(t, false)[0], f32::from(t.r()) / 255.0);
    }

    #[test]
    fn pack_colors_matches_single_color_conversion() {
        // Per-vertex packing must match the single-color path so a uniform
        // per-vertex list renders identically to a single `color`.
        let c = Color32::from_rgba_unmultiplied(200, 100, 50, 180);
        for srgb_target in [false, true] {
            assert_eq!(pack_colors(&[c], srgb_target)[0], gpu_color(c, srgb_target));
        }
    }

    #[test]
    fn line_style_default_and_builders() {
        let c = CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::WHITE);
        assert_eq!(c.line_style, LineStyle::Solid);
        assert_eq!(c.gap_color, None);

        let c = c
            .with_line_style(LineStyle::Dashed)
            .with_gap_color(Color32::BLACK);
        assert_eq!(c.line_style, LineStyle::Dashed);
        assert_eq!(c.gap_color, Some(Color32::BLACK));
    }

    /// Run `curve.wgsl`'s `dash_on` on the GPU for each phase.
    fn dash_on_gpu(cum: [f32; 4], phases: &[f32]) -> Vec<bool> {
        use wgpu::util::DeviceExt as _;
        let rs = crate::test_util::render_state();
        let source = format!(
            "{}{}
            @group(0) @binding(10) var<storage, read> phases: array<f32>;
            @group(0) @binding(11) var<storage, read_write> on: array<u32>;
            @compute @workgroup_size(1)
            fn probe(@builtin(global_invocation_id) id: vec3<u32>) {{
                let cum = vec4<f32>({:?}, {:?}, {:?}, {:?});
                on[id.x] = u32(dash_on(phases[id.x], cum));
            }}",
            include_str!("shaders/gl_line.wgsl"),
            include_str!("shaders/curve.wgsl"),
            cum[0],
            cum[1],
            cum[2],
            cum[3],
        );
        let module = rs
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
        let pipeline = rs
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("probe"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        let input = rs
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(phases),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let size = std::mem::size_of_val(phases) as u64;
        let buffer = |usage| {
            rs.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let output = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let bind_group = rs.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = rs
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(phases.len() as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
        rs.queue.submit([encoder.finish()]);
        read.slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        rs.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = read.slice(..).get_mapped_range().unwrap();
        bytemuck::cast_slice::<u8, u32>(&data)
            .iter()
            .map(|&v| v != 0)
            .collect()
    }

    /// silx's gap is `(dist > dash.x && dist < dash.y) || dist > dash.z`
    /// (GLPlotCurve.py:342), so a phase on a dash's end is still drawn.
    #[test]
    fn a_dash_includes_both_of_its_boundaries() {
        assert_eq!(
            dash_on_gpu([2.0, 3.0, 5.0, 8.0], &[0.0, 2.0, 2.5, 3.0, 4.0, 5.0, 5.5],),
            [true, true, false, true, true, true, false],
        );
    }

    #[test]
    fn dash_spec_solid_and_none_are_undashed() {
        assert_eq!(LineStyle::Solid.dash_spec(1.0), None);
        assert_eq!(LineStyle::None.dash_spec(1.0), None);
    }

    #[test]
    fn dash_spec_boundaries_and_period() {
        // Dashed at unit 1: silx (3.7, 1.6, 3.7, 1.6) -> cumulative [3.7, 5.3, 9.0, 10.6].
        let (cum, off) = LineStyle::Dashed.dash_spec(1.0).expect("dashed");
        for (a, b) in cum.iter().zip([3.7, 5.3, 9.0, 10.6]) {
            assert!((a - b).abs() < 1e-5, "{cum:?}");
        }
        assert_eq!(off, 0.0);

        // Dash-dot: silx (6.4, 1.6, 1, 1.6).
        let (cum, _) = LineStyle::DashDot.dash_spec(1.0).expect("dashdot");
        for (a, b) in cum.iter().zip([6.4, 8.0, 9.0, 10.6]) {
            assert!((a - b).abs() < 1e-5, "{cum:?}");
        }
    }

    #[test]
    fn dash_spec_scales_with_width() {
        // Patterns scale with the unit (no minimum): unit 2 doubles them.
        let (cum, _) = LineStyle::Dashed.dash_spec(2.0).expect("dashed");
        for (a, b) in cum.iter().zip([7.4, 10.6, 18.0, 21.2]) {
            assert!((a - b).abs() < 1e-4, "{cum:?}");
        }
    }

    #[test]
    fn dash_spec_custom_pattern_and_offset() {
        let style = LineStyle::Custom {
            offset: 2.0,
            pattern: vec![3.0, 1.0],
        };
        // A 2-length pattern is doubled, and the offset scales like the lengths.
        let (cum, off) = style.dash_spec(2.0).expect("custom");
        assert_eq!(cum, [6.0, 8.0, 14.0, 16.0]);
        assert_eq!(off, 4.0);

        // A degenerate (empty / zero-period) custom pattern is treated as solid.
        let empty = LineStyle::Custom {
            offset: 0.0,
            pattern: vec![],
        };
        assert_eq!(empty.dash_spec(1.0), None);
    }

    #[test]
    fn cumulative_arclen_matches_pixel_distance() {
        use crate::core::transform::{Axis, Transform};
        use egui::{Rect, pos2};

        // A linear transform; the cumulative pixel arc length must equal the sum
        // of `data_to_pixel` distances (the on-screen length the dashes span).
        let area = Rect::from_min_max(pos2(50.0, 30.0), pos2(450.0, 230.0));
        let t = Transform::with_axes(Axis::linear(-2.0, 6.0), Axis::linear(1.0, 9.0), area);
        let ortho = t.ortho_matrix_f64(1.0);
        let viewport = [area.width(), area.height()];

        let x = [-2.0, 0.0, 3.0, 6.0];
        let y = [1.0, 4.0, 2.0, 9.0];
        let positions: Vec<[f32; 2]> = x
            .iter()
            .zip(&y)
            .map(|(&x, &y)| [x as f32, y as f32])
            .collect();
        let lens = cumulative_arclen(&positions, &DataOffset::default().compose(&ortho), viewport);
        assert_eq!(lens.len(), 4);
        assert_eq!(lens[0], 0.0);
        assert!(lens.windows(2).all(|w| w[1] >= w[0]), "non-decreasing");

        let mut expected = 0.0f32;
        for i in 1..x.len() {
            let a = t.data_to_pixel(x[i - 1], y[i - 1]);
            let b = t.data_to_pixel(x[i], y[i]);
            expected += (b - a).length();
        }
        let total = *lens.last().unwrap();
        assert!(
            (total - expected).abs() <= 1e-2,
            "arc length {total} vs pixel distance {expected}"
        );
    }

    #[test]
    fn cumulative_arclen_restarts_after_a_non_finite_point() {
        use crate::core::transform::{Axis, Transform};
        use egui::{Rect, pos2};

        // silx distancesFromArrays([0,3,6,nan,10,13,16], [0,4,8,1,0,4,8]) =
        // [0, 5, 10, nan, 0, 5, 10]: the distance restarts after each gap.
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(16.0, 8.0));
        let t = Transform::with_axes(Axis::linear(0.0, 16.0), Axis::linear(0.0, 8.0), area);
        let ortho = t.ortho_matrix_f64(1.0);
        let x = [0.0, 3.0, 6.0, f32::NAN, 10.0, 13.0, 16.0];
        let y = [0.0, 4.0, 8.0, 1.0, 0.0, 4.0, 8.0];
        let positions: Vec<[f32; 2]> = x.iter().zip(&y).map(|(&x, &y)| [x, y]).collect();
        let lens = cumulative_arclen(
            &positions,
            &DataOffset::default().compose(&ortho),
            [16.0, 8.0],
        );
        assert_eq!(&lens[..3], &[0.0, 5.0, 10.0]);
        assert_eq!(&lens[4..], &[0.0, 5.0, 10.0]);
    }

    #[test]
    fn fill_default_and_builders() {
        let c = CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::WHITE);
        assert!(!c.fill);
        assert_eq!(c.baseline, Baseline::Scalar(0.0));

        let c = c.with_fill(Baseline::Scalar(-2.0));
        assert!(c.fill);
        assert_eq!(c.baseline, Baseline::Scalar(-2.0));
    }

    #[test]
    fn baseline_values_broadcasts_scalar_and_passes_through_per_point() {
        assert_eq!(
            Baseline::Scalar(3.0).values(3, Scale::Linear, 0.0),
            vec![3.0, 3.0, 3.0]
        );
        assert_eq!(
            Baseline::PerPoint(vec![1.0, 2.0, 3.0]).values(3, Scale::Linear, 0.0),
            vec![1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn baseline_values_on_log_y_are_scaled_with_non_positive_at_minus_38() {
        // GLPlotCurve.py:1211-1222, then less the offset.
        assert_eq!(
            Baseline::Scalar(0.0).values(2, Scale::Log10, 1.0),
            vec![-39.0, -39.0]
        );
        assert_eq!(
            Baseline::PerPoint(vec![100.0, -1.0]).values(2, Scale::Log10, 1.0),
            vec![1.0, -39.0]
        );
    }

    #[test]
    #[should_panic(expected = "per-point baseline must have one entry per vertex")]
    fn with_fill_per_point_rejects_length_mismatch() {
        CurveData::new(vec![0.0, 1.0, 2.0], vec![0.0, 1.0, 0.0], Color32::WHITE)
            .with_fill(Baseline::PerPoint(vec![0.0, 0.0]));
    }

    #[test]
    fn error_bars_default_and_builders() {
        let c = CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::WHITE);
        assert_eq!(c.x_error, None);
        assert_eq!(c.y_error, None);

        let c = c
            .with_x_error(ErrorBars::Symmetric(0.5))
            .with_y_error(ErrorBars::PerPoint(vec![0.1, 0.2]));
        assert_eq!(c.x_error, Some(ErrorBars::Symmetric(0.5)));
        assert_eq!(c.y_error, Some(ErrorBars::PerPoint(vec![0.1, 0.2])));
    }

    #[test]
    fn error_bars_magnitudes_per_variant() {
        assert_eq!(ErrorBars::Symmetric(0.5).magnitudes(0), (0.5, 0.5));
        assert_eq!(
            ErrorBars::PerPoint(vec![0.1, 0.3]).magnitudes(1),
            (0.3, 0.3)
        );
        assert_eq!(
            ErrorBars::Asymmetric {
                lower: vec![0.2, 0.4],
                upper: vec![1.0, 2.0],
            }
            .magnitudes(1),
            (0.4, 2.0)
        );
    }

    #[test]
    #[should_panic(expected = "per-point error must have one entry per vertex")]
    fn with_y_error_per_point_rejects_length_mismatch() {
        CurveData::new(vec![0.0, 1.0, 2.0], vec![0.0, 1.0, 0.0], Color32::WHITE)
            .with_y_error(ErrorBars::PerPoint(vec![0.1, 0.2]));
    }

    #[test]
    #[should_panic(expected = "asymmetric error `upper` must have one entry per vertex")]
    fn with_x_error_asymmetric_rejects_length_mismatch() {
        CurveData::new(vec![0.0, 1.0], vec![0.0, 1.0], Color32::WHITE).with_x_error(
            ErrorBars::Asymmetric {
                lower: vec![0.1, 0.2],
                upper: vec![0.3],
            },
        );
    }

    /// The render frame and error-bar segments of a float64 curve on linear axes.
    fn errorbar_segs(
        x: &[f64],
        y: &[f64],
        x_error: Option<&ErrorBars>,
        y_error: Option<&ErrorBars>,
    ) -> (DataOffset, Vec<[f32; 4]>) {
        let data = CurvePickData {
            x,
            y,
            x_error,
            y_error,
            precision: &DataPrecision::F64,
        };
        let g = build_geometry(&data, false, &Baseline::Scalar(0.0), [Scale::Linear; 2]);
        (g.origin, g.segs)
    }

    #[test]
    fn build_errorbar_segments_y_error_geometry() {
        // One point at (2, 5) with a symmetric y error of 1.0 yields a vertical
        // bar (4 -> 6) plus a horizontal cap at each end (offset +/- cap px in
        // x), relative to the minimum (2, 4).
        let cap = 1.0;
        let (origin, segs) = errorbar_segs(&[2.0], &[5.0], None, Some(&ErrorBars::Symmetric(1.0)));
        assert_eq!(origin, DataOffset::new(2.0, 4.0));
        assert_eq!(
            segs,
            vec![
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 2.0, 0.0, 0.0],
                [0.0, 0.0, -cap, 0.0],
                [0.0, 0.0, cap, 0.0],
                [0.0, 2.0, -cap, 0.0],
                [0.0, 2.0, cap, 0.0],
            ]
        );
    }

    #[test]
    fn build_errorbar_segments_x_error_geometry() {
        // One point at (2, 5) with an asymmetric x error (lower 1, upper 2)
        // yields a horizontal bar (1 -> 4) plus a vertical cap at each end
        // (offset +/- cap px in y), relative to the minimum (1, 5).
        let cap = 1.0;
        let error = ErrorBars::Asymmetric {
            lower: vec![1.0],
            upper: vec![2.0],
        };
        let (origin, segs) = errorbar_segs(&[2.0], &[5.0], Some(&error), None);
        assert_eq!(origin, DataOffset::new(1.0, 5.0));
        assert_eq!(
            segs,
            vec![
                [0.0, 0.0, 0.0, 0.0],
                [3.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, -cap],
                [0.0, 0.0, 0.0, cap],
                [3.0, 0.0, 0.0, -cap],
                [3.0, 0.0, 0.0, cap],
            ]
        );
    }

    #[test]
    fn build_errorbar_segments_counts_scale_with_active_axes() {
        let x = vec![0.0, 1.0, 2.0];
        let y = vec![0.0, 1.0, 2.0];
        // No errors -> no segments.
        assert!(errorbar_segs(&x, &y, None, None).1.is_empty());
        // One axis -> 3 segments (6 entries) per point.
        let one = errorbar_segs(&x, &y, None, Some(&ErrorBars::Symmetric(1.0))).1;
        assert_eq!(one.len(), 3 * 2 * x.len());
        // Both axes -> 6 segments (12 entries) per point.
        let both = errorbar_segs(
            &x,
            &y,
            Some(&ErrorBars::Symmetric(0.5)),
            Some(&ErrorBars::Symmetric(1.0)),
        )
        .1;
        assert_eq!(both.len(), 6 * 2 * x.len());
    }

    #[test]
    fn build_geometry_stores_float64_log_data_as_silx_gl() {
        // GL scales float64 on the CPU, then stores it in float32 less the
        // scaled minimum (BackendOpenGL.py:961-1019, GLPlotCurve.py:1194-1204).
        let x = [1e6, 1e6 + 30.0];
        let data = CurvePickData {
            x: &x,
            y: &x,
            x_error: None,
            y_error: None,
            precision: &DataPrecision::F64,
        };
        let g = build_geometry(&data, false, &Baseline::Scalar(0.0), [Scale::Log10; 2]);
        assert_eq!(g.origin, DataOffset::new(6.0, 6.0));
        let far = ((1e6f64 + 30.0).log10() - 6.0) as f32;
        assert_eq!(g.positions, vec![[0.0, 0.0], [far, far]]);
    }

    #[test]
    fn build_geometry_puts_float32_log_error_ends_at_the_host_store() {
        // The host's store puts the vertex at log10 2 and its error ends at
        // 2 - 0.5 and 2 + 0.25, where the data, 10 +/- 1, say log10 1 -0.05
        // +0.04: the store's extents, not rsplot's, give the ends.
        let precision = DataPrecision::F32 {
            log10: [
                None,
                Some(crate::core::curve_pick::Log10Store {
                    values: std::sync::Arc::from([2.0_f32]),
                    extents: Some(std::sync::Arc::from([(0.5_f32, 0.25_f32)])),
                    bounds: (1.5, 2.25),
                }),
            ],
        };
        let data = CurvePickData {
            x: &[3.0],
            y: &[10.0],
            x_error: None,
            y_error: Some(&ErrorBars::Symmetric(1.0)),
            precision: &precision,
        };
        let axis_scale = [Scale::Linear, Scale::Log10];
        let g = build_geometry(&data, false, &Baseline::Scalar(0.0), axis_scale);
        assert_eq!(g.origin, DataOffset::new(3.0, 1.5));
        assert_eq!(g.positions, vec![[0.0, 0.5]]);
        // The bar from the low end to the high end, ahead of its caps.
        assert_eq!(g.segs[..2], [[0.0, 0.0, 0.0, 0.0], [0.0, 0.75, 0.0, 0.0]]);
    }
}
