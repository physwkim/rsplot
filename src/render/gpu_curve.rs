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

use crate::core::curve_pick::DataPrecision;
use crate::core::items::{
    Baseline, DEFAULT_PLOT_SYMBOL_SIZE, ErrorBars, LineStyle, Symbol, points_to_px,
};

use crate::core::decimate::min_max_decimate;
use crate::core::transform::{DataOffset, OrthoMatrix, Scale, YAxis, scale_codes};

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

/// `log10(e) = 1 / ln(10)`, to turn a natural log into log10 — equals the
/// literal `INV_LN10` in `curve.wgsl`, so CPU-side pixel projection (for dash
/// arc length) matches the shader's `apply_scale` exactly.
const INV_LN10: f32 = std::f32::consts::LOG10_E;

/// Params block for the curve shader. Field order is laid out so the natural
/// `repr(C)` offsets coincide with WGSL std140 alignment (all `vec4`s first at
/// 16-aligned offsets, then `vec2`s at 8-aligned, then scalars): mat4 @0, vec4
/// @64, vec4 @80, vec4 @96, vec2 @112, vec2 @120, f32 @128/132/136/140; total
/// 144. Matches `Params` in `curve.wgsl`.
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
    /// Per-axis scale code (x, y): 0 linear, 1 log10, 2 asinh.
    axis_scale: [u32; 2],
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
    /// `p < cum[0]` or `cum[1] <= p < cum[2]`; `cum[3]` is the period.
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

/// Params block for the fill shader. Field order keeps `repr(C)` offsets
/// std140-aligned: mat4 @0, vec4 @64, vec2 @80, vec2 @88; total 96. Matches
/// `Params` in `fill.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FillParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    axis_scale: [u32; 2],
    _pad: [f32; 2],
}

/// Params block for the error-bar shader. Same layout as the marker block up
/// to the line width: mat4 @0, vec4 @64, vec2 @80, vec2 @88, f32 @96; total 112.
/// Matches `Params` in `errorbars.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ErrorBarParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    axis_scale: [u32; 2],
    viewport_px: [f32; 2],
    /// Half the error-bar line width, in physical pixels.
    half_width_px: f32,
    /// Half the end-cap length, in physical pixels.
    cap_half_px: f32,
    _pad: [f32; 2],
}

/// Params block for the marker shader. Layout matches `Params` in
/// `markers.wgsl` (std140: mat4 @0, vec4 @64, vec2 @80, vec2 @88, f32 @96,
/// u32 @100, f32 @104; padded to 112). `use_vertex_color` consumes one of the
/// former `_pad` slots, so the 112-byte std140 size is unchanged (see the
/// `marker_params_std140_size_unchanged` test).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MarkerParams {
    ortho: [[f32; 4]; 4],
    color: [f32; 4],
    axis_scale: [u32; 2],
    viewport_px: [f32; 2],
    /// Half the marker size, in physical pixels.
    half_size_px: f32,
    /// Symbol code; see [`Symbol::code`].
    symbol: u32,
    /// 1.0 to take each marker's color from the per-vertex color buffer
    /// (binding 2), else 0.0 to use the uniform `color`.
    use_vertex_color: f32,
    _pad: f32,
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
                    include_str!("shaders/axis_scale.wgsl"),
                    include_str!("shaders/curve.wgsl")
                )
                .into(),
            ),
        });
        let marker_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot markers"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/axis_scale.wgsl"),
                    include_str!("shaders/markers.wgsl")
                )
                .into(),
            ),
        });
        let fill_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot fill"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/axis_scale.wgsl"),
                    include_str!("shaders/fill.wgsl")
                )
                .into(),
            ),
        });
        let errorbar_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot errorbars"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("shaders/axis_scale.wgsl"),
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
    /// The `(ortho, axis_scale, viewport_px)` the arc length was last computed
    /// for, or `None` when never computed; lets [`Self::ensure_arclen`] skip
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
    /// Fill baseline and error-bar sources, kept so the vertices can be
    /// re-packed when the active [`Self::offset`] changes.
    src_baseline: Baseline,
    src_x_error: Option<ErrorBars>,
    src_y_error: Option<ErrorBars>,
    /// The data minimum (f64) every vertex is stored relative to (silx
    /// `offset`); fixed per upload.
    origin: DataOffset,
    /// The origin in effect: [`Self::origin`] with log axes zeroed (the shader
    /// takes `log10` of the raw coordinate). The ortho matrix is composed with
    /// this, so buffer vertices and matrix always agree.
    offset: DataOffset,
    /// The `axis_scale` the buffers were last packed for.
    axis_scale: [Scale; 2],
}

/// The `(ortho, axis_scale, viewport_px)` a curve's dash arc length was last
/// computed for; an unchanged value means the arc length can be reused.
type ArclenKey = (OrthoMatrix, [Scale; 2], [f32; 2]);

/// Whether `xs` is monotonically non-decreasing.
fn is_monotonic(xs: &[f64]) -> bool {
    xs.windows(2).all(|w| w[0] <= w[1])
}

/// Pack equal-length f64 x/y into the `[f32; 2]` positions the shader reads,
/// relative to `offset`.
fn pack(x: &[f64], y: &[f64], offset: DataOffset) -> Vec<[f32; 2]> {
    x.iter()
        .zip(y)
        .map(|(&x, &y)| offset.relative(x, y))
        .collect()
}

/// The f64 origin a curve's vertices are stored against: the data minimum
/// including error bars, as silx `GLPlotCurve.py:1194-1204` (`xMin`, `yMin`).
fn data_origin(
    x: &[f64],
    y: &[f64],
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
) -> DataOffset {
    let min_of = |v: &[f64], err: Option<&ErrorBars>| {
        v.iter()
            .enumerate()
            .map(|(i, &c)| err.map_or(c, |e| c - e.magnitudes(i).0))
            .filter(|c| c.is_finite())
            .fold(f64::INFINITY, f64::min)
    };
    DataOffset::new(min_of(x, x_error), min_of(y, y_error))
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

/// Project one data point to the shader's pixel space — NDC (`ortho * point`,
/// perspective divide) scaled by half the viewport. Mirrors `to_ndc` in
/// `curve.wgsl` (column-major matrix, log10 via `ln * INV_LN10`) so CPU dash arc
/// length matches the geometry the GPU rasterizes. The origin is the data-area
/// center, but only distances between points are used, so the offset cancels.
fn project_px(
    point: [f32; 2],
    ortho: &[[f32; 4]; 4],
    axis_scale: [Scale; 2],
    half_vp: [f32; 2],
) -> [f32; 2] {
    let [sx, sy] = [0, 1].map(|i| match axis_scale[i] {
        Scale::Linear => point[i],
        Scale::Log10 => point[i].ln() * INV_LN10,
        Scale::Asinh => point[i].asinh(),
    });
    let cx = ortho[0][0] * sx + ortho[1][0] * sy + ortho[3][0];
    let cy = ortho[0][1] * sx + ortho[1][1] * sy + ortho[3][1];
    let cw = ortho[0][3] * sx + ortho[1][3] * sy + ortho[3][3];
    [cx / cw * half_vp[0], cy / cw * half_vp[1]]
}

/// Cumulative pixel arc length along the polyline: entry `i` is the summed
/// pixel distance from vertex 0 to vertex `i` (so entry 0 is 0). Used as the
/// dash parameter so dashes have a uniform on-screen period regardless of how
/// the data is sampled or zoomed.
fn cumulative_arclen(
    x: &[f64],
    y: &[f64],
    offset: DataOffset,
    ortho: &OrthoMatrix,
    axis_scale: [Scale; 2],
    viewport_px: [f32; 2],
) -> Vec<f32> {
    let ortho = offset.compose(ortho);
    let half_vp = [viewport_px[0] * 0.5, viewport_px[1] * 0.5];
    let mut out = Vec::with_capacity(x.len());
    let mut acc = 0.0f32;
    let mut prev: Option<[f32; 2]> = None;
    for (&px, &py) in x.iter().zip(y) {
        // silx distancesFromArrays: a non-finite point ends the sub-line and the
        // distance restarts at 0 after it.
        if !(px.is_finite() && py.is_finite()) {
            out.push(f32::NAN);
            acc = 0.0;
            prev = None;
            continue;
        }
        let p = project_px(offset.relative(px, py), &ortho, axis_scale, half_vp);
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

/// Framebuffer pixels per silx point: `1 / 72 * dpi`, dpi = 96 * pixels_per_point.
fn points_to_device_px(points: f32, pixels_per_point: f32) -> f32 {
    points_to_px(points) * pixels_per_point
}

/// Half length of an error-bar cap in framebuffer pixels: silx draws the cap as
/// a V_LINE/H_LINE marker, whose size rounds to the nearest odd integer
/// (GLPlotCurve.py:906).
fn errorbar_cap_half_px(pixels_per_point: f32) -> f32 {
    let size = points_to_device_px(ERRORBAR_CAP_SIZE_PT, pixels_per_point);
    ((size / 2.0).floor() * 2.0 + 1.0) / 2.0
}

/// Build the error-bar line segments as pairs of vertices, each vertex
/// `[anchor_x, anchor_y, cap_x, cap_y]`: the shader maps the data anchor through
/// the transform and then adds `cap * cap_half_px`, so caps keep a fixed pixel
/// size at any zoom. `cap` is a unit direction (-1, 0 or 1). Each point contributes a bar plus two
/// end caps per active error axis. The result is transform-independent, so it is
/// built once at upload, not per frame. Anchors are relative to `offset`.
fn build_errorbar_segments(
    x: &[f64],
    y: &[f64],
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
    offset: DataOffset,
) -> Vec<[f32; 4]> {
    let cap = 1.0;
    let mut segs = Vec::new();
    let mut push = |a: [f32; 4], b: [f32; 4]| {
        segs.push(a);
        segs.push(b);
    };
    for i in 0..x.len() {
        let [xi, yi] = offset.relative(x[i], y[i]);
        if let Some(e) = y_error {
            let (lo, hi) = e.bounds(i);
            let (bot, top) = (yi - lo, yi + hi);
            // Vertical bar, then horizontal caps at each end.
            push([xi, bot, 0.0, 0.0], [xi, top, 0.0, 0.0]);
            push([xi, bot, -cap, 0.0], [xi, bot, cap, 0.0]);
            push([xi, top, -cap, 0.0], [xi, top, cap, 0.0]);
        }
        if let Some(e) = x_error {
            let (lo, hi) = e.bounds(i);
            let (left, right) = (xi - lo, xi + hi);
            // Horizontal bar, then vertical caps at each end.
            push([left, yi, 0.0, 0.0], [right, yi, 0.0, 0.0]);
            push([left, yi, 0.0, -cap], [left, yi, 0.0, cap]);
            push([right, yi, 0.0, -cap], [right, yi, 0.0, cap]);
        }
    }
    segs
}

/// The vertex data a curve uploads, all relative to one [`DataOffset`].
struct Geometry {
    positions: Vec<[f32; 2]>,
    /// Fill baseline y per vertex; empty unless filled.
    baseline: Vec<f32>,
    segs: Vec<[f32; 4]>,
}

fn build_geometry(
    x: &[f64],
    y: &[f64],
    fill: bool,
    baseline: &Baseline,
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
    offset: DataOffset,
) -> Geometry {
    Geometry {
        positions: pack(x, y, offset),
        baseline: if fill {
            baseline.values(x.len(), offset.y)
        } else {
            Vec::new()
        },
        segs: build_errorbar_segments(x, y, x_error, y_error, offset),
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
        let origin = data_origin(
            &curve.x,
            &curve.y,
            curve.x_error.as_ref(),
            curve.y_error.as_ref(),
        );
        let geometry = build_geometry(
            &curve.x,
            &curve.y,
            curve.fill,
            &curve.baseline,
            curve.x_error.as_ref(),
            curve.y_error.as_ref(),
            origin,
        );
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
            origin,
            offset: origin,
            axis_scale: [Scale::Linear; 2],
        };
        // Seed the params blocks; the per-frame transform/viewport overwrite them.
        gpu.write_uniforms(queue, IDENTITY, [Scale::Linear; 2], [1.0, 1.0], 1.0);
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
        let origin = data_origin(
            &curve.x,
            &curve.y,
            curve.x_error.as_ref(),
            curve.y_error.as_ref(),
        );
        let offset = origin.for_axes(self.axis_scale);
        let Geometry {
            positions,
            baseline,
            segs,
        } = build_geometry(
            &curve.x,
            &curve.y,
            curve.fill,
            &curve.baseline,
            curve.x_error.as_ref(),
            curve.y_error.as_ref(),
            offset,
        );
        if segs.len() as u32 > self.errorbar_capacity {
            return false;
        }
        self.origin = origin;
        self.offset = offset;
        self.src_baseline = curve.baseline.clone();
        self.src_x_error = curve.x_error.clone();
        self.src_y_error = curve.y_error.clone();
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
        self.monotonic_x = is_monotonic(&curve.x);
        self.decimate_key = None;
        self.arclen_key = None;
        true
    }

    /// Re-pack every vertex buffer when the active offset changes with
    /// `axis_scale` (log axes use a zero origin). Must run each frame before
    /// [`Self::ensure_decimated`] and [`Self::write_uniforms`].
    pub(crate) fn sync_axis_scale(&mut self, queue: &wgpu::Queue, axis_scale: [Scale; 2]) {
        self.axis_scale = axis_scale;
        let offset = self.origin.for_axes(axis_scale);
        if offset == self.offset {
            return;
        }
        self.offset = offset;
        let g = build_geometry(
            &self.src_x,
            &self.src_y,
            self.fill,
            &self.src_baseline,
            self.src_x_error.as_ref(),
            self.src_y_error.as_ref(),
            offset,
        );
        if !g.positions.is_empty() {
            queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&g.positions));
        }
        if !g.baseline.is_empty() {
            queue.write_buffer(&self.baseline_buf, 0, bytemuck::cast_slice(&g.baseline));
        }
        if !g.segs.is_empty() {
            queue.write_buffer(&self.errorbar_segs, 0, bytemuck::cast_slice(&g.segs));
        }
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
                let positions = pack(&self.src_x, &self.src_y, self.offset);
                if !positions.is_empty() {
                    queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&positions));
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

        let (dx, dy) = min_max_decimate(&self.src_x, &self.src_y, x_min, x_max, bins);
        let positions = pack(&dx, &dy, self.offset);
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
        axis_scale: [Scale; 2],
        viewport_px: [f32; 2],
    ) {
        if !self.line_style.is_dashed() {
            return; // solid line: arc length is never sampled
        }
        let key = (ortho, axis_scale, viewport_px);
        if self.arclen_key == Some(key) {
            return; // view unchanged since the last computation
        }
        // Dashed curves never decimate, so the drawn points are the full source.
        let lens = cumulative_arclen(
            &self.src_x,
            &self.src_y,
            self.offset,
            &ortho,
            axis_scale,
            viewport_px,
        );
        if !lens.is_empty() {
            queue.write_buffer(&self.arclen, 0, bytemuck::cast_slice(&lens));
        }
        self.arclen_key = Some(key);
    }

    /// Update the per-frame data->NDC transform, axis-scale flags, and data-area
    /// pixel size (re-stamping the color, width, and dash pattern too).
    /// `axis_scale` is the `[x, y]` axis scales; `viewport_px` is the
    /// data area in physical pixels, used to keep the line width uniform in
    /// pixel space.
    pub(crate) fn write_uniforms(
        &self,
        queue: &wgpu::Queue,
        ortho: OrthoMatrix,
        axis_scale: [Scale; 2],
        viewport_px: [f32; 2],
        pixels_per_point: f32,
    ) {
        let ortho = self.offset.compose(&ortho);
        let width_px = points_to_device_px(self.width, pixels_per_point);
        let (dash_cum, dash_offset) = self
            .line_style
            .dash_spec(width_px)
            .unwrap_or(([0.0; 4], 0.0));
        let params = CurveParams {
            ortho,
            color: self.color,
            gap_color: self.gap_color.unwrap_or([0.0; 4]),
            dash_cum,
            axis_scale: scale_codes(axis_scale),
            viewport_px,
            half_width_px: 0.5 * width_px,
            use_vertex_color: if self.vertex_color { 1.0 } else { 0.0 },
            dash_offset,
            use_gap_color: if self.gap_color.is_some() { 1.0 } else { 0.0 },
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        // Marker params share the same transform/viewport; symbol code is the
        // sentinel `0` (unused) when no marker is set. The drawn size honors the
        // silx per-symbol overrides (pixel = 1px, point shrinks, strokes round to
        // odd) via `render_size_px`.
        let render_size = self
            .symbol
            .map_or(self.marker_size * pixels_per_point, |s| {
                s.render_size_px(self.marker_size, pixels_per_point)
            });
        let marker = MarkerParams {
            ortho,
            color: self.color,
            axis_scale: scale_codes(axis_scale),
            viewport_px,
            half_size_px: 0.5 * render_size,
            symbol: self.symbol.map_or(0, Symbol::code),
            // Per-point marker color when the curve carries per-vertex colors
            // (silx scatter cloud), shared with the line pipeline's flag.
            use_vertex_color: if self.vertex_color { 1.0 } else { 0.0 },
            _pad: 0.0,
        };
        queue.write_buffer(&self.marker_params, 0, bytemuck::bytes_of(&marker));

        // Fill params share the transform; the fill takes the curve color.
        let fill = FillParams {
            ortho,
            color: self.color,
            axis_scale: scale_codes(axis_scale),
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.fill_params, 0, bytemuck::bytes_of(&fill));

        // Error-bar params share the transform; bars are always opaque black
        // (silx builds `_ErrorBars` without a colour, GLPlotCurve.py:979, 1237)
        // with a fixed pixel width.
        let errorbar = ErrorBarParams {
            ortho,
            color: [0.0, 0.0, 0.0, 1.0],
            axis_scale: scale_codes(axis_scale),
            viewport_px,
            half_width_px: 0.5 * points_to_device_px(ERRORBAR_WIDTH_PT, pixels_per_point),
            cap_half_px: errorbar_cap_half_px(pixels_per_point),
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.errorbar_params, 0, bytemuck::bytes_of(&errorbar));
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
        let ortho = t.ortho_matrix_f64();
        let viewport = [area.width(), area.height()];

        let x = vec![-2.0, 0.0, 3.0, 6.0];
        let y = vec![1.0, 4.0, 2.0, 9.0];
        let lens = cumulative_arclen(
            &x,
            &y,
            DataOffset::default(),
            &ortho,
            [Scale::Linear; 2],
            viewport,
        );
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
        let ortho = t.ortho_matrix_f64();
        let x = vec![0.0, 3.0, 6.0, f64::NAN, 10.0, 13.0, 16.0];
        let y = vec![0.0, 4.0, 8.0, 1.0, 0.0, 4.0, 8.0];
        let lens = cumulative_arclen(
            &x,
            &y,
            DataOffset::default(),
            &ortho,
            [Scale::Linear; 2],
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
        assert_eq!(Baseline::Scalar(3.0).values(3, 0.0), vec![3.0, 3.0, 3.0]);
        assert_eq!(
            Baseline::PerPoint(vec![1.0, 2.0, 3.0]).values(3, 0.0),
            vec![1.0, 2.0, 3.0]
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
    fn error_bars_bounds_per_variant() {
        assert_eq!(ErrorBars::Symmetric(0.5).bounds(0), (0.5, 0.5));
        assert_eq!(ErrorBars::PerPoint(vec![0.1, 0.3]).bounds(1), (0.3, 0.3));
        assert_eq!(
            ErrorBars::Asymmetric {
                lower: vec![0.2, 0.4],
                upper: vec![1.0, 2.0],
            }
            .bounds(1),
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

    #[test]
    fn build_errorbar_segments_y_error_geometry() {
        // One point at (2, 5) with a symmetric y error of 1.0 yields a vertical
        // bar (4 -> 6) plus a horizontal cap at each end (offset +/- cap px in x).
        let cap = 1.0;
        let segs = build_errorbar_segments(
            &[2.0],
            &[5.0],
            None,
            Some(&ErrorBars::Symmetric(1.0)),
            DataOffset::default(),
        );
        assert_eq!(
            segs,
            vec![
                [2.0, 4.0, 0.0, 0.0],
                [2.0, 6.0, 0.0, 0.0],
                [2.0, 4.0, -cap, 0.0],
                [2.0, 4.0, cap, 0.0],
                [2.0, 6.0, -cap, 0.0],
                [2.0, 6.0, cap, 0.0],
            ]
        );
    }

    #[test]
    fn build_errorbar_segments_x_error_geometry() {
        // One point at (2, 5) with an asymmetric x error (lower 1, upper 2)
        // yields a horizontal bar (1 -> 4) plus a vertical cap at each end
        // (offset +/- cap px in y).
        let cap = 1.0;
        let segs = build_errorbar_segments(
            &[2.0],
            &[5.0],
            Some(&ErrorBars::Asymmetric {
                lower: vec![1.0],
                upper: vec![2.0],
            }),
            None,
            DataOffset::default(),
        );
        assert_eq!(
            segs,
            vec![
                [1.0, 5.0, 0.0, 0.0],
                [4.0, 5.0, 0.0, 0.0],
                [1.0, 5.0, 0.0, -cap],
                [1.0, 5.0, 0.0, cap],
                [4.0, 5.0, 0.0, -cap],
                [4.0, 5.0, 0.0, cap],
            ]
        );
    }

    #[test]
    fn build_errorbar_segments_counts_scale_with_active_axes() {
        let x = vec![0.0, 1.0, 2.0];
        let y = vec![0.0, 1.0, 2.0];
        // No errors -> no segments.
        assert!(build_errorbar_segments(&x, &y, None, None, DataOffset::default()).is_empty());
        // One axis -> 3 segments (6 entries) per point.
        let one = build_errorbar_segments(
            &x,
            &y,
            None,
            Some(&ErrorBars::Symmetric(1.0)),
            DataOffset::default(),
        );
        assert_eq!(one.len(), 3 * 2 * x.len());
        // Both axes -> 6 segments (12 entries) per point.
        let both = build_errorbar_segments(
            &x,
            &y,
            Some(&ErrorBars::Symmetric(0.5)),
            Some(&ErrorBars::Symmetric(1.0)),
            DataOffset::default(),
        );
        assert_eq!(both.len(), 6 * 2 * x.len());
    }
}
