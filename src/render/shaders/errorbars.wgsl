// Error-bar shader: draw per-point error bars (a bar plus two end caps) as
// fixed-pixel-width antialiased line segments; bars are GL_LINE_SMOOTH lines,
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
    viewport_px: vec2<f32>,  // data-area size in physical pixels
    half_width_px: f32,      // half the error-bar line width, in physical pixels
    cap_half_px: f32,        // half the end-cap length, in physical pixels
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var<storage, read> segs: array<vec4<f32>>;

// The points are already in the axes' scaled space (silx scales curves on
// the CPU), so the map to clip space is linear.
fn to_ndc(p: vec2<f32>) -> vec2<f32> {
    let clip = params.ortho * vec4<f32>(p, 0.0, 1.0);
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
    // This vertex and the segment's endpoints, in pixels from the viewport centre.
    @location(2) px: vec2<f32>,
    @location(3) @interpolate(flat) ends: vec4<f32>,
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
    var dir = vec2<f32>(0.0, 0.0);
    if (len > 1e-6) {
        dir = delta / len;
        normal = vec2<f32>(-dir.y, dir.x);
    }

    let ep = endpoint[corner];
    let base = select(px0, px1, ep == 1u);
    // Expand the quad by 1 px beyond half_width_px for the AA feather zone.
    let expanded_half_w = params.half_width_px + 1.0;
    // Bars have no cap offset at either end; caps have one at both.
    let is_cap = any(segs[i0].zw != vec2<f32>(0.0));
    let bar_reach = gl_line_end_reach(params.half_width_px) * select(-1.0, 1.0, ep == 1u);
    let reach = select(bar_reach, 0.0, is_cap);
    let pos_px = base + dir * reach + normal * (expanded_half_w * side[corner]);

    var out: VsOut;
    out.pos = vec4<f32>(pos_px / half_vp, 0.0, 1.0);
    out.dist = expanded_half_w * side[corner];
    out.is_cap = select(0.0, 1.0, is_cap);
    out.px = pos_px;
    out.ends = vec4<f32>(px0, px1);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bar = gl_line_coverage(params.half_width_px, in.dist);
    // Caps are silx H_LINE / V_LINE markers: smoothstep(1.5, 0.5, |d|), 2 px thick.
    let cap = smoothstep(1.5, 0.5, abs(in.dist));
    if (in.is_cap > 0.5) {
        return params.color * cap;
    }
    if (!gl_line_end_covers(params.half_width_px, in.ends.xy, in.ends.zw, in.px)) {
        discard;
    }
    return params.color * bar;
}
