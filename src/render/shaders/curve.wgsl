// Polyline shader: expand each segment of a data-space polyline into a
// screen-space quad of a given pixel width, transformed to clip space via the
// shared data->NDC ortho matrix and filled with either a single uniform color
// or a per-vertex color interpolated along each segment.
//
// The points live in a read-only storage buffer; a non-instanced draw of
// 6 * (segment count) vertices builds two triangles per segment. Offsetting in
// pixel space (using the data-area viewport size) keeps the width uniform
// regardless of the data aspect ratio. Segments have no joins and end as silx's
// GL_LINE_STRIP segments do (gl_line.wgsl). Each quad is expanded by 1 px beyond
// the nominal half-width; the fragment shader sets each pixel's alpha from the
// area the line covers (gl_line.wgsl), giving analytical AA without MSAA.
//
// When `use_vertex_color` is set, each quad vertex takes the color of its own
// endpoint (point `seg` or `seg+1`), so the rasterizer interpolates a gradient
// along the segment (silx per-point line color, doc/design.md §13 B1).
//
// Dashing: each vertex carries its cumulative pixel arc length (CPU-computed in
// the current view), interpolated to the fragment. A `dash_cum` boundary set
// decides, by the phase within one period, whether a fragment is in an "on"
// (drawn) or "off" (gap) span; gaps are either discarded or filled with
// `gap_color` (silx linestyle / gapcolor, doc/design.md §13 B1).

struct Params {
    ortho: mat4x4<f32>,
    // Linear, premultiplied RGBA (already alpha-multiplied on the CPU side).
    color: vec4<f32>,
    gap_color: vec4<f32>,       // dashed-gap fill (premultiplied); used if use_gap_color
    dash_cum: vec4<f32>,        // cumulative dash boundaries; .w = period (0 = solid)
    viewport_px: vec2<f32>,     // data-area size in physical pixels
    half_width_px: f32,         // half the line width, in physical pixels
    use_vertex_color: f32,      // >0.5 to take color from `vcolors` per vertex
    dash_offset: f32,           // phase offset added to arc length before the dash test
    use_gap_color: f32,         // >0.5 to fill gaps with gap_color, else discard
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var<storage, read> points: array<vec2<f32>>;
// Per-vertex premultiplied RGBA (target encoding), one per point. A 1-element placeholder
// when `use_vertex_color` is 0 (never sampled, but the binding must be present).
@group(0) @binding(2) var<storage, read> vcolors: array<vec4<f32>>;
// Per-vertex cumulative pixel arc length. A 1-element placeholder when the line
// is solid (never sampled for the dash test, but the binding must be present).
@group(0) @binding(3) var<storage, read> arclen: array<f32>;

// The points are already in the axes' scaled space (silx scales curves on
// the CPU), so the map to clip space is linear.
fn to_ndc(p: vec2<f32>) -> vec2<f32> {
    let clip = params.ortho * vec4<f32>(p, 0.0, 1.0);
    return clip.xy / clip.w;
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    // The two endpoint colors, mixed per fragment by `t`.
    @location(0) @interpolate(flat) color0: vec4<f32>,
    // Cumulative pixel arc length, interpolated along the segment for dashing.
    @location(1) arc: f32,
    // Signed perpendicular distance from the segment centre, in pixels.
    // The quad is expanded by 1 px on each side beyond half_width_px to
    // accommodate the AA feather zone; |dist| == half_width_px + 1 at the
    // outer edge, 0 at the centre.
    @location(2) dist: f32,
    // Position along the segment, 0 at its start and 1 at its end.
    @location(3) t: f32,
    @location(4) @interpolate(flat) color1: vec4<f32>,
    // This vertex and the segment's endpoints, in pixels from the viewport centre.
    @location(5) px: vec2<f32>,
    @location(6) @interpolate(flat) ends: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let seg = vid / 6u;
    let corner = vid % 6u;

    // Per-corner endpoint selector (0 = segment start, 1 = segment end) and the
    // perpendicular offset side, for the two triangles (start-, start+, end-)
    // and (end-, start+, end+). Function-local `var` arrays so the dynamic index
    // works on every backend.
    var endpoint = array<u32, 6>(0u, 0u, 1u, 1u, 0u, 1u);
    var side = array<f32, 6>(-1.0, 1.0, -1.0, -1.0, 1.0, 1.0);

    let half_vp = params.viewport_px * 0.5;
    // Endpoints in pixel space (NDC scaled by half the viewport).
    let px0 = to_ndc(points[seg]) * half_vp;
    let px1 = to_ndc(points[seg + 1u]) * half_vp;

    // Perpendicular unit vector in pixels; degenerate (zero-length) segments
    // collapse to a zero offset and draw nothing.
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
    // Expand the quad by 1 px beyond half_width_px to give the AA feather zone
    // a full pixel of coverage without clipping.
    let expanded_half_w = params.half_width_px + 1.0;
    let side_f = side[corner];
    let reach = gl_line_end_reach(params.half_width_px) * select(-1.0, 1.0, ep == 1u);
    let pos_px = base + dir * reach + normal * (expanded_half_w * side_f);
    let t = f32(ep) + reach / max(len, 1e-6);

    // The endpoints' colors and arc lengths. Clamp the indices to the bound array
    // length to stay in-bounds for the placeholder buffers when per-vertex color /
    // dashing is off.
    let c0 = min(seg, arrayLength(&vcolors) - 1u);
    let c1 = min(seg + 1u, arrayLength(&vcolors) - 1u);
    let per_vertex = params.use_vertex_color > 0.5;
    let a0 = arclen[min(seg, arrayLength(&arclen) - 1u)];
    let a1 = arclen[min(seg + 1u, arrayLength(&arclen) - 1u)];

    var out: VsOut;
    out.pos = vec4<f32>(pos_px / half_vp, 0.0, 1.0);
    out.color0 = select(params.color, vcolors[c0], per_vertex);
    out.color1 = select(params.color, vcolors[c1], per_vertex);
    out.arc = mix(a0, a1, t);
    out.dist = expanded_half_w * side_f;
    out.t = t;
    out.px = pos_px;
    out.ends = vec4<f32>(px0, px1);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (!gl_line_end_covers(params.half_width_px, in.ends.xy, in.ends.zw, in.px)) {
        discard;
    }
    let color = mix(in.color0, in.color1, clamp(in.t, 0.0, 1.0));
    // The quad's 1 px expansion covers the pixels the edge only partly covers.
    let aa = gl_line_coverage(params.half_width_px, in.dist);

    let period = params.dash_cum.w;
    if (period <= 0.0) {
        return color * aa; // solid line
    }
    // Phase within one dash period (in physical pixels).
    let s = in.arc + params.dash_offset;
    let p = s - floor(s / period) * period;
    // "On" spans: [0, cum.x) and [cum.y, cum.z). Everything else is a gap.
    let on = (p < params.dash_cum.x) || (p >= params.dash_cum.y && p < params.dash_cum.z);
    if (on) {
        return color * aa;
    }
    if (params.use_gap_color > 0.5) {
        return params.gap_color * aa;
    }
    discard;
    // Unreachable payload: the fragment is discarded above, but a
    // function-terminal `discard` with no following `return` makes naga's
    // HLSL backend emit a path that FXC rejects (X3507 "not all control paths
    // return a value") on the Direct3D-12 backend. The trailing return keeps
    // the shader portable; its value is never written.
    return vec4<f32>(0.0);
}
