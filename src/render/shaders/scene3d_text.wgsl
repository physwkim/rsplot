// 3D text labels — silx `Text2D`: a texture drawn as a screen-aligned,
// pixel-sized quad centred on a world anchor (align/valign center), depth-tested
// at the anchor's depth like the rest of the scene. Shares the point pipeline's
// params block (MVP, fog, viewport).

struct Params {
    mvp: mat4x4<f32>,
    fog_info: vec4<f32>,
    fog_color: vec4<f32>,
    view_row_z: vec4<f32>,
    viewport: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) anchor: vec3<f32>,
    @location(1) size: vec2<f32>,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[vi];
    let c = params.mvp * vec4<f32>(anchor, 1.0);
    // The anchor in framebuffer pixels (y up); the quad's lower-left corner is
    // snapped to a whole pixel so the glyph texels map one to one.
    let centre = (c.xy / c.w * 0.5 + vec2<f32>(0.5)) * params.viewport;
    let lower_left = floor(centre - size * 0.5 + vec2<f32>(0.5));
    let px = lower_left + corner * size;
    var out: VsOut;
    let ndc = (px / params.viewport - vec2<f32>(0.5)) * 2.0;
    out.clip = vec4<f32>(ndc * c.w, c.z, c.w);
    // Texture row 0 is the top of the text.
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let color = textureSample(tex, samp, in.uv);
    if (color.a == 0.0) {
        discard;
    }
    return color;
}
