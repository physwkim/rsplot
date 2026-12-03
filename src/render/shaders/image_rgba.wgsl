// Direct RGBA image (silx addImage with an RGBA array): no colormap / LUT.
//
// Same quad as image.wgsl (the image's data-space rect mapped to NDC by the
// ortho matrix), but the fragment samples the RGBA texture directly and
// multiplies the global alpha. The texture's format puts the sampled texel in
// the render target's encoding (gpu_image.rs `color_texel_format`), so no
// conversion happens here. Used when the image is RGBA rather than a scalar
// field (doc/design.md §5·§6).

struct Params {
    ortho: mat4x4<f32>,
    rect: vec4<f32>,     // data-space extent: (x0, y0, x1, y1)
    axis_scale: vec2<u32>, // per axis: 0 linear, 1 log10, 2 asinh
    alpha: f32,
    tie_shift_px: f32,   // GL_TIE_SHIFT in physical pixels
};

fn apply_scale(p: vec2<f32>) -> vec2<f32> {
    return axis_apply(p, params.axis_scale);
}

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var rgba_tex: texture_2d<f32>; // 8-bit RGBA, target encoding
@group(0) @binding(2) var rgba_samp: sampler;         // non-filtering (nearest)

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) scaled: vec2<f32>, // the vertex position in axis-scale space
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    // Two triangles forming the unit quad in [0,1]^2.
    var verts = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let t = verts[vid];

    let dx = mix(params.rect.x, params.rect.z, t.x);
    let dy = mix(params.rect.y, params.rect.w, t.y);
    let eff = apply_scale(vec2<f32>(dx, dy));

    var out: VsOut;
    out.pos = params.ortho * vec4<f32>(eff, 0.0, 1.0);
    // uv.y = 0 at the bottom vertex, so texture row 0 is at the bottom (origin
    // lower-left), matching the scalar image convention.
    out.uv = t;
    out.scaled = eff;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // On a non-linear axis, revert the interpolated scaled position to data
    // space and locate it in the image rect (silx GLPlotImage fragTransform).
    // The GL tie shift moves the quad's coverage down, not its texels.
    let scaled = in.scaled + dpdy(in.scaled) * params.tie_shift_px;
    let linear_uv = in.uv + dpdy(in.uv) * params.tie_shift_px;
    let pos = axis_revert(scaled, params.axis_scale);
    let nl_uv = (pos - params.rect.xy) / (params.rect.zw - params.rect.xy);
    let uv = select(linear_uv, nl_uv, params.axis_scale != vec2<u32>(0u, 0u));
    let c = textureSample(rgba_tex, rgba_samp, uv);
    return vec4<f32>(c.rgb, c.a * params.alpha);
}
