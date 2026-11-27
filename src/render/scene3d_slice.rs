//! A slice of a scalar volume drawn by sampling a 3D texture per fragment — the
//! wgpu port of silx `scene/cutplane.py` `ColormapMesh3D`, used by the cut plane.
//!
//! The volume is uploaded once as an `R32Float` 3D texture (shared by every
//! slice that holds the same [`Scene3dVolume`] allocation); the triangles carry
//! their position in the volume's own voxel frame as the texture coordinate, so
//! item transforms and clip planes move the vertices and leave the sampling
//! position alone. The colormap runs in `shaders/scene3d_slice.wgsl`.

use std::sync::Arc;

use egui_wgpu::wgpu;

use super::gpu_scene3d::ImageInterpolation;

/// Samples of a scalar volume, `(depth, height, width)` row-major with `width`
/// contiguous. Cloning shares the samples; the GPU texture is keyed on the
/// allocation.
#[derive(Clone)]
pub struct Scene3dVolume {
    /// The samples, `depth * height * width` of them.
    pub data: Arc<Vec<f32>>,
    /// Number of z layers.
    pub depth: usize,
    /// Number of rows per layer.
    pub height: usize,
    /// Number of samples per row.
    pub width: usize,
}

impl std::fmt::Debug for Scene3dVolume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Scene3dVolume({}x{}x{})",
            self.width, self.height, self.depth
        )
    }
}

/// The colormap of a slice, in the form the shader consumes (silx
/// `function.Colormap` uniforms plus the LUT texture).
#[derive(Clone, Debug)]
pub struct Scene3dSliceColormap {
    /// 256 premultiplied-linear RGBA8 entries.
    pub lut: Vec<[u8; 4]>,
    /// Premultiplied-linear RGBA8 colour of NaN samples.
    pub nan_color: [u8; 4],
    /// Normalization code (`Normalization::code`).
    pub normalization: u32,
    /// Normalization transform of the range minimum.
    pub cmap_min: f32,
    /// `1 / (transform(vmax) - transform(vmin))`, 0 for a degenerate range.
    pub cmap_one_over_range: f32,
    /// Exponent of the gamma normalization.
    pub gamma: f32,
}

/// One slice of a volume: a triangle list with, per vertex, its world position
/// and its position in the volume's voxel frame (silx `ColormapMesh3D` with
/// `dataScale * position` as texture coordinate).
#[derive(Clone, Debug)]
pub struct Scene3dSliceMesh {
    /// The sampled volume.
    pub volume: Scene3dVolume,
    /// World-space triangle-list vertices (length a multiple of 3).
    pub vertices: Vec<[f32; 3]>,
    /// Per-vertex position in the volume's voxel frame (same length).
    pub tex_coords: Vec<[f32; 3]>,
    /// GL NEAREST vs GL_LINEAR sampling.
    pub interpolation: ImageInterpolation,
    /// Colormap applied to the sampled values.
    pub colormap: Scene3dSliceColormap,
    /// silx `displayValuesBelowMin`: when false, samples that normalize to 0
    /// are discarded.
    pub display_values_below_min: bool,
    /// silx `textureOffset`, in normalised texture units.
    pub tex_offset: [f32; 3],
}

/// Per-vertex data of a slice: world position and voxel-frame position.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct SliceVertex {
    pos: [f32; 3],
    tex: [f32; 3],
}

const SLICE_VERTEX_ATTRS: [wgpu::VertexAttribute; 2] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 12,
        shader_location: 1,
    },
];

/// Mirror of the shader's `Slice` uniform block.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SliceParams {
    size: [f32; 4],
    tex_offset: [f32; 4],
    nan_color: [f32; 4],
    cmap_min: f32,
    cmap_one_over_range: f32,
    gamma: f32,
    norm: u32,
    interp: u32,
    below_min: u32,
    pad: [u32; 2],
}

/// The slice render pipeline and its group(1) layout.
pub(crate) struct SlicePipeline {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl SlicePipeline {
    /// Build the pipeline: group 0 is the scene params layout shared with the
    /// image pipeline; it blends and depth-tests like an image quad.
    pub(crate) fn new(
        device: &wgpu::Device,
        scene_bgl: &wgpu::BindGroupLayout,
        target_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rsplot scene3d slice"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/scene3d_slice.wgsl").into()),
        });
        let texture_entry = |binding, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rsplot scene3d slice bgl"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D3),
                texture_entry(1, wgpu::TextureViewDimension::D2),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rsplot scene3d slice layout"),
            bind_group_layouts: &[Some(scene_bgl), Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rsplot scene3d slice"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<SliceVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &SLICE_VERTEX_ATTRS,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { bgl, pipeline }
    }

    pub(crate) fn render_pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }
}

/// A volume uploaded as a 3D texture, keyed on the sample allocation it was
/// made from (the `Arc` is held, so the key cannot be reused while cached).
pub(crate) struct VolumeTexture {
    data: Arc<Vec<f32>>,
    view: wgpu::TextureView,
}

/// One uploaded slice: its vertices and bind group.
pub(crate) struct SliceGpu {
    pub(crate) vbuf: wgpu::Buffer,
    pub(crate) bind_group: wgpu::BindGroup,
    pub(crate) vertex_count: u32,
}

/// The volume texture for `volume`, reusing one from `cache` when it was made
/// from the same sample allocation, and `None` when the volume exceeds the
/// device's 3D texture limit or its sample count is wrong.
fn volume_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    volume: &Scene3dVolume,
    cache: &[VolumeTexture],
) -> Option<VolumeTexture> {
    let (w, h, d) = (volume.width, volume.height, volume.depth);
    let limit = device.limits().max_texture_dimension_3d as usize;
    if w == 0 || h == 0 || d == 0 || w.max(h).max(d) > limit || volume.data.len() != w * h * d {
        return None;
    }
    if let Some(hit) = cache.iter().find(|t| Arc::ptr_eq(&t.data, &volume.data)) {
        return Some(VolumeTexture {
            data: hit.data.clone(),
            view: hit.view.clone(),
        });
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rsplot scene3d volume"),
        size: wgpu::Extent3d {
            width: w as u32,
            height: h as u32,
            depth_or_array_layers: d as u32,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&volume.data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w as u32 * 4),
            rows_per_image: Some(h as u32),
        },
        texture.size(),
    );
    Some(VolumeTexture {
        data: volume.data.clone(),
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
    })
}

/// Upload `meshes`, reusing the volume textures in `cache`; returns the slices
/// and the textures they use (the next cache). A degenerate mesh (empty,
/// mismatched coordinate count, a vertex count not a multiple of three, a bad
/// volume) is skipped.
pub(crate) fn build_slices(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &SlicePipeline,
    meshes: &[Scene3dSliceMesh],
    cache: &[VolumeTexture],
) -> (Vec<SliceGpu>, Vec<VolumeTexture>) {
    use wgpu::util::DeviceExt;
    let mut slices = Vec::new();
    let mut textures: Vec<VolumeTexture> = Vec::new();
    for mesh in meshes {
        if mesh.vertices.is_empty()
            || mesh.vertices.len() != mesh.tex_coords.len()
            || !mesh.vertices.len().is_multiple_of(3)
            || mesh.colormap.lut.len() != 256
        {
            continue;
        }
        let known =
            |list: &[VolumeTexture]| list.iter().any(|t| Arc::ptr_eq(&t.data, &mesh.volume.data));
        let tex = if known(&textures) {
            None
        } else {
            let Some(t) = volume_texture(device, queue, &mesh.volume, cache) else {
                continue;
            };
            textures.push(t);
            None::<()>
        };
        let _ = tex;
        let Some(volume) = textures
            .iter()
            .find(|t| Arc::ptr_eq(&t.data, &mesh.volume.data))
        else {
            continue;
        };
        let lut = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("rsplot scene3d slice lut"),
                size: wgpu::Extent3d {
                    width: 256,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Premultiplied-linear stored verbatim, as the image textures.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&mesh.colormap.lut),
        );
        let nan = mesh.colormap.nan_color.map(|c| f32::from(c) / 255.0);
        let size = [
            mesh.volume.width as f32,
            mesh.volume.height as f32,
            mesh.volume.depth as f32,
            0.0,
        ];
        let params = SliceParams {
            size,
            tex_offset: [
                mesh.tex_offset[0],
                mesh.tex_offset[1],
                mesh.tex_offset[2],
                0.0,
            ],
            nan_color: nan,
            cmap_min: mesh.colormap.cmap_min,
            cmap_one_over_range: mesh.colormap.cmap_one_over_range,
            gamma: mesh.colormap.gamma,
            norm: mesh.colormap.normalization,
            interp: u32::from(mesh.interpolation == ImageInterpolation::Linear),
            below_min: u32::from(mesh.display_values_below_min),
            pad: [0; 2],
        };
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rsplot scene3d slice params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rsplot scene3d slice bind group"),
            layout: &pipeline.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&volume.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &lut.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: ubuf.as_entire_binding(),
                },
            ],
        });
        let verts: Vec<SliceVertex> = mesh
            .vertices
            .iter()
            .zip(&mesh.tex_coords)
            .map(|(&pos, &tex)| SliceVertex { pos, tex })
            .collect();
        let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rsplot scene3d slice vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        slices.push(SliceGpu {
            vbuf,
            bind_group,
            vertex_count: verts.len() as u32,
        });
    }
    (slices, textures)
}
