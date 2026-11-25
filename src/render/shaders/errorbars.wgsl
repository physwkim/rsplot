// Error-bar shader: draw per-point error bars (a bar plus two end caps) as
// fixed-pixel-width antialiased line segments; bars ramp like GL_LINE_SMOOTH,
// caps like silx's H_LINE / V_LINE markers.
//
// Each segment is two consecutive `segs` entries; an entry `vec4(anchor_x,
// anchor_y, cap_x, cap_y)` is a data anchor plus a unit cap direction. The
// anchor is mapped through the shared data->NDC ortho matrix to pixel space,
// then `cap * cap_half_px` is added, so the caps keep a constant
// pixel size at any zoom. A non-instanced draw of 6 * (segment count) vertices
// builds two triangles per segment, exactly like the line (doc/design.md §13 B1).

struct Params {
    ortho: mat4x4<f32>,
    color: vec4<f32>,        // premultiplied RGBA (target encoding)
    axis_log: vec2<f32>,     // 1.0 if that axis is log10, else 0.0
    viewport_px: vec2<f32>,  // data-area size in physical pixels
    half_width_px: f32,      // half the error-bar line width, in physical pixels
    cap_half_px: f32,        // half the end-cap length, in physical pixels
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var<storage, read> segs: array<vec4<f32>>;

// 1 / ln(10), to turn the natural log into log10.
const INV_LN10: f32 = 0.4342944819032518;

// Map a data coordinate to the affine (transformed) space the ortho matrix
// expects: identity for a linear axis, log10 for a log axis. Matches `apply_scale`
// in curve.wgsl / core::transform::Axis::norm (doc/design.md §4).
fn apply_scale(p: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        select(p.x, log(p.x) * INV_LN10, params.axis_log.x > 0.5),
        select(p.y, log(p.y) * INV_LN10, params.axis_log.y > 0.5),
    );
}

fn to_ndc(p: vec2<f32>) -> vec2<f32> {
    let clip = params.ortho * vec4<f32>(apply_scale(p), 0.0, 1.0);
    return clip.xy / clip.w;
}

// Pixel-space position of one segment endpoint: the data anchor mapped to pixels
// plus the endpoint's cap offset (so caps keep a constant pixel size).
fn endpoint_px(e: vec4<f32>, half_vp: vec2<f32>) -> vec2<f32> {
    return to_ndc(e.xy) * half_vp + e.zw * params.cap_half_px;
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) dist: f32,  // signed perpendicular distance from the segment axis, px
    @location(1) @interpolate(flat) is_cap: f32,  // 1.0 for an end cap, 0.0 for a bar
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let seg = vid / 6u;
    let corner = vid % 6u;

    // Per-corner endpoint selector (0 = segment start, 1 = end) and the
    // perpendicular offset side, for the two triangles (start-, start+, end-)
    // and (end-, start+, end+). Function-local `var` arrays so the dynamic index
    // works on every backend.
    var endpoint = array<u32, 6>(0u, 0u, 1u, 1u, 0u, 1u);
    var side = array<f32, 6>(-1.0, 1.0, -1.0, -1.0, 1.0, 1.0);

    let half_vp = params.viewport_px * 0.5;
    // Two endpoint entries per segment; clamp guards the 1-element placeholder
    // buffer bound when the curve has no error bars (the draw is skipped then,
    // but the binding must still be in range).
    let n = arrayLength(&segs);
    let i0 = min(2u * seg, n - 1u);
    let i1 = min(2u * seg + 1u, n - 1u);
    let px0 = endpoint_px(segs[i0], half_vp);
    let px1 = endpoint_px(segs[i1], half_vp);

    // Perpendicular unit vector in pixels; degenerate (zero-length) segments
    // collapse to a zero offset and draw nothing (e.g. a zero-error point).
    let delta = px1 - px0;
    let len = length(delta);
    var normal = vec2<f32>(0.0, 0.0);
    if (len > 1e-6) {
        let dir = delta / len;
        normal = vec2<f32>(-dir.y, dir.x);
    }

    let ep = endpoint[corner];
    let base = select(px0, px1, ep == 1u);
    // Expand the quad by 1 px beyond half_width_px for the AA feather zone.
    let expanded_half_w = params.half_width_px + 1.0;
    let pos_px = base + normal * (expanded_half_w * side[corner]);

    var out: VsOut;
    out.pos = vec4<f32>(pos_px / half_vp, 0.0, 1.0);
    out.dist = expanded_half_w * side[corner];
    // Bars have no cap offset at either end; caps have one at both.
    out.is_cap = select(0.0, 1.0, any(segs[i0].zw != vec2<f32>(0.0)));
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // GL_LINE_SMOOTH coverage, as curve.wgsl: a 1 px linear ramp centred on the
    // nominal edge, so a bar's column sum is its width at any sub-pixel phase.
    let bar = clamp(params.half_width_px + 0.5 - abs(in.dist), 0.0, 1.0);
    // Caps are silx H_LINE / V_LINE markers: smoothstep(1.5, 0.5, |d|), 2 px thick.
    let cap = smoothstep(1.5, 0.5, abs(in.dist));
    return params.color * select(bar, cap, in.is_cap > 0.5);
}
