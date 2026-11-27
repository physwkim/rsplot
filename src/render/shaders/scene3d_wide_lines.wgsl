// 3D wide lines — GL `glLineWidth(w)` for w > 1, which wgpu lines (always 1 px)
// cannot do. Each segment is one instance, expanded to a screen-space quad
// `width` pixels across: along the minor axis for aliased lines, perpendicular for smooth ones. Shares
// the point pipeline's params block (MVP, fog, viewport).

struct Params {
    mvp: mat4x4<f32>,
    fog_info: vec4<f32>,
    fog_color: vec4<f32>,
    view_row_z: vec4<f32>,
    viewport: vec2<f32>,
    _pad: vec2<f32>,
    inv_mvp: mat4x4<f32>,
};

@group(0) @binding(0) var<storage, read> params: Params;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) cam_z: f32,
    // Line start in `gl_FragCoord` space (lower-left, pixel centre at .5, plus
    // the 0.5 px shift silx adds, `primitives.py:569`) and the dash [on, off]
    // lengths (off == 0: solid).
    @location(2) @interpolate(flat) origin: vec2<f32>,
    @location(3) @interpolate(flat) dash: vec2<f32>,
    // World position of the fragment and the kept half-space `(n, d)`: a
    // fragment with `n·world + d < 0` is discarded, as silx clips per fragment.
    @location(4) world: vec3<f32>,
    @location(5) @interpolate(flat) clip_plane: vec4<f32>,
};

// Smallest clip-space w kept; endpoints behind the eye are moved along the
// segment to it so the screen direction stays defined.
const W_MIN: f32 = 1e-4;

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) pa: vec3<f32>,
    @location(1) ca: vec4<f32>,
    @location(2) pb: vec3<f32>,
    @location(3) cb: vec4<f32>,
    @location(4) width: f32,
    @location(5) dash: vec2<f32>,
    @location(6) smooth_line: f32,
    @location(7) clip_plane: vec4<f32>,
) -> VsOut {
    // Two triangles: (end 0/1, side -1/+1).
    var ends = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    var sides = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    let end = ends[vi];
    let side = sides[vi];

    var a = params.mvp * vec4<f32>(pa, 1.0);
    var b = params.mvp * vec4<f32>(pb, 1.0);
    var za = dot(params.view_row_z, vec4<f32>(pa, 1.0));
    var zb = dot(params.view_row_z, vec4<f32>(pb, 1.0));
    var out: VsOut;
    if (a.w < W_MIN && b.w < W_MIN) {
        out.clip = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        out.color = ca;
        out.cam_z = 0.0;
        out.origin = vec2<f32>(0.0, 0.0);
        out.dash = vec2<f32>(0.0, 0.0);
        out.world = vec3<f32>(0.0, 0.0, 0.0);
        out.clip_plane = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }
    if (a.w < W_MIN) {
        let t = (W_MIN - a.w) / (b.w - a.w);
        a = mix(a, b, t);
        za = mix(za, zb, t);
    } else if (b.w < W_MIN) {
        let t = (W_MIN - b.w) / (a.w - b.w);
        b = mix(b, a, t);
        zb = mix(zb, za, t);
    }

    // Screen-space direction in pixels, then its normal.
    let half = params.viewport * 0.5;
    let sa = a.xy / a.w * half;
    let sb = b.xy / b.w * half;
    var dir = sb - sa;
    if (length(dir) < 1e-6) {
        dir = vec2<f32>(1.0, 0.0);
    }
    // GL aliased wide lines are `width` pixels along the minor axis (columns of
    // `width` pixels for an x-major line); GL_LINE_SMOOTH ones (silx `Lines.smooth`)
    // are rectangles `width` across the segment.
    var normal = vec2<f32>(0.0, 1.0);
    if (smooth_line > 0.5) {
        normal = normalize(vec2<f32>(-dir.y, dir.x));
    } else if (abs(dir.x) < abs(dir.y)) {
        normal = vec2<f32>(1.0, 0.0);
    }

    let p = mix(a, b, end);
    let offset_px = normal * side * width * 0.5;
    let offset_ndc = offset_px / half;
    out.clip = vec4<f32>(p.xy + offset_ndc * p.w, p.z, p.w);
    out.color = mix(ca, cb, end);
    out.cam_z = mix(za, zb, end);
    let origin_ndc = sa / half;
    out.origin = (origin_ndc + vec2<f32>(1.0, 1.0)) * half + vec2<f32>(0.5, 0.5);
    out.dash = dash;
    let corner_ndc = vec4<f32>(p.xy / p.w + offset_ndc, p.z / p.w, 1.0);
    let world = params.inv_mvp * corner_ndc;
    out.world = world.xyz / world.w;
    out.clip_plane = clip_plane;
    return out;
}

// Linear fog, as scene3d_points.wgsl (premultiplied colour).
fn apply_fog(color: vec4<f32>, cam_z: f32) -> vec4<f32> {
    if (params.fog_info.z == 0.0) {
        return color;
    }
    let factor = clamp(params.fog_info.x * (cam_z - params.fog_info.y), 0.0, 1.0);
    let rgb = mix(color.rgb, params.fog_color.rgb * color.a, factor);
    return vec4<f32>(rgb, color.a);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (dot(in.clip_plane.xyz, in.world) + in.clip_plane.w < 0.0) {
        discard;
    }
    let period = in.dash.x + in.dash.y;
    // silx: `mod(distance(vOriginFragCoord, gl_FragCoord.xy), on + off) > on`;
    // wgpu's framebuffer y runs down, GL's up.
    let frag = vec2<f32>(in.clip.x, params.viewport.y - in.clip.y);
    let dist = distance(in.origin, frag);
    if (period > 0.0 && (dist - floor(dist / period) * period) > in.dash.x) {
        discard;
    }
    return apply_fog(in.color, in.cam_z);
}
