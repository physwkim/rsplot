// Cut-plane slice shader — port of silx scene/cutplane.py `ColormapMesh3D`.
//
// The volume is one R32Float 3D texture; each fragment reads it at its own
// position (`vTexCoords = dataScale * position + texCoordsOffset`) with GL
// NEAREST or GL_LINEAR + CLAMP_TO_EDGE, then applies silx's colormap GLSL
// (scene/function.py `Colormap`): normalise, optional below-min discard, the
// NaN colour, and a NEAREST lookup in the 256-entry LUT. R32Float is not
// filterable, so linear is done by hand with textureLoad at GL's texel-centre
// convention (centre of texel i at i + 0.5).
//
// Group 0 is the scene params block shared with `scene3d_image.wgsl`.

struct Params {
    mvp: mat4x4<f32>,
    fog_info: vec4<f32>,
    fog_color: vec4<f32>,
    view_row_z: vec4<f32>,
};

struct Slice {
    // Volume size in voxels (x = width, y = height, z = depth).
    size: vec4<f32>,
    // silx `textureOffset`, in normalised texture units.
    tex_offset: vec4<f32>,
    // Premultiplied-linear nan colour.
    nan_color: vec4<f32>,
    cmap_min: f32,
    cmap_one_over_range: f32,
    gamma: f32,
    // 0 linear, 1 log, 2 sqrt, 3 gamma, 4 arcsinh.
    norm: u32,
    // 0 nearest, 1 linear.
    interp: u32,
    // silx `displayValuesBelowMin`.
    below_min: u32,
    pad0: u32,
    pad1: u32,
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(1) @binding(0) var volume: texture_3d<f32>;
@group(1) @binding(1) var lut: texture_2d<f32>;
@group(1) @binding(2) var<uniform> slice: Slice;

const INV_LN10: f32 = 0.4342944819032518;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) tex: vec3<f32>,
    @location(1) cam_z: f32,
};

@vertex
fn vs_main(@location(0) pos: vec3<f32>, @location(1) tex: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.clip = params.mvp * vec4<f32>(pos, 1.0);
    out.tex = tex;
    out.cam_z = dot(params.view_row_z, vec4<f32>(pos, 1.0));
    return out;
}

// Linear fog, as scene3d_image.wgsl (colours are premultiplied).
fn apply_fog(color: vec4<f32>, cam_z: f32) -> vec4<f32> {
    if (params.fog_info.z == 0.0) {
        return color;
    }
    let factor = clamp(params.fog_info.x * (cam_z - params.fog_info.y), 0.0, 1.0);
    let rgb = mix(color.rgb, params.fog_color.rgb * color.a, factor);
    return vec4<f32>(rgb, color.a);
}

fn is_nan_f32(v: f32) -> bool {
    return (bitcast<u32>(v) & 0x7fffffffu) > 0x7f800000u;
}

fn texel(coord: vec3<i32>, size: vec3<i32>) -> f32 {
    let c = clamp(coord, vec3<i32>(0, 0, 0), size - vec3<i32>(1, 1, 1));
    return textureLoad(volume, c, 0).r;
}

// The volume value at texel-space position `t` (one unit per voxel, voxel i
// spanning [i, i + 1)).
fn sample_volume(t: vec3<f32>) -> f32 {
    let size = vec3<i32>(textureDimensions(volume));
    if (slice.interp == 1u) {
        let q = t - vec3<f32>(0.5, 0.5, 0.5);
        let b = vec3<i32>(floor(q));
        let f = q - floor(q);
        let c000 = texel(b, size);
        let c100 = texel(b + vec3<i32>(1, 0, 0), size);
        let c010 = texel(b + vec3<i32>(0, 1, 0), size);
        let c110 = texel(b + vec3<i32>(1, 1, 0), size);
        let c001 = texel(b + vec3<i32>(0, 0, 1), size);
        let c101 = texel(b + vec3<i32>(1, 0, 1), size);
        let c011 = texel(b + vec3<i32>(0, 1, 1), size);
        let c111 = texel(b + vec3<i32>(1, 1, 1), size);
        let z0 = mix(mix(c000, c100, f.x), mix(c010, c110, f.x), f.y);
        let z1 = mix(mix(c001, c101, f.x), mix(c011, c111, f.x), f.y);
        return mix(z0, z1, f.z);
    }
    return texel(vec3<i32>(floor(t)), size);
}

// silx function.py `Colormap` normalisation: log10 and sqrt send value <= 0 to 0.
fn normalize_value(raw: f32) -> f32 {
    if (slice.norm == 1u) {
        if (raw > 0.0) {
            return clamp(slice.cmap_one_over_range * (INV_LN10 * log(raw) - slice.cmap_min), 0.0, 1.0);
        }
        return 0.0;
    } else if (slice.norm == 2u) {
        if (raw > 0.0) {
            return clamp(slice.cmap_one_over_range * (sqrt(raw) - slice.cmap_min), 0.0, 1.0);
        }
        return 0.0;
    } else if (slice.norm == 3u) {
        return pow(clamp(slice.cmap_one_over_range * (raw - slice.cmap_min), 0.0, 1.0), slice.gamma);
    } else if (slice.norm == 4u) {
        return clamp(slice.cmap_one_over_range * (asinh(raw) - slice.cmap_min), 0.0, 1.0);
    }
    return clamp(slice.cmap_one_over_range * (raw - slice.cmap_min), 0.0, 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let size = slice.size.xyz;
    let t = (in.tex / size + slice.tex_offset.xyz) * size;
    let v = sample_volume(t);
    // silx runs the below-min discard on the normalised value, before the isnan
    // test. Log and sqrt turn NaN into 0.0 and are discarded; a linear NaN stays
    // NaN and takes the nan colour.
    if (is_nan_f32(v)) {
        if (slice.below_min == 0u && (slice.norm == 1u || slice.norm == 2u)) {
            discard;
        }
        return apply_fog(slice.nan_color, in.cam_z);
    }
    // A degenerate range (one_over_range 0) times an infinite sample is NaN:
    // fall back to the low colour, as `Colormap::lut_index`.
    var value = normalize_value(v);
    if (is_nan_f32(value)) {
        value = 0.0;
    }
    if (slice.below_min == 0u && value == 0.0) {
        discard;
    }
    // NEAREST lookup in the 256-wide LUT texture (MIRRORED_REPEAT at 1.0
    // lands on the last texel).
    let index = min(u32(value * 256.0), 255u);
    let color = textureLoad(lut, vec2<i32>(i32(index), 0), 0);
    return apply_fog(color, in.cam_z);
}
