// Marker shader: draw a pixel-sized symbol at each polyline point.
//
// A non-instanced draw of 6 * point-count vertices builds one screen-space quad
// per point (read from the same storage buffer as the line). The quad spans
// local coords uv ∈ [-1, 1]²; the fragment shader outputs the symbol's
// coverage (silx `alphaSymbol`) and discards zero-coverage pixels. Sizes are in physical pixels, uniform under any
// data aspect ratio or zoom (doc/design.md §13 B2).

struct Params {
    ortho: mat4x4<f32>,
    color: vec4<f32>,
    viewport_px: vec2<f32>,   // data-area size in physical pixels
    half_size_px: f32,        // half the marker size, in physical pixels
    // 0 circle, 1 square, 2 cross, 3 plus, 4 triangle, 5 diamond, 6 point,
    // 7 pixel, 8 vertical line, 9 horizontal line, 10..13 tick left/right/up/down,
    // 14..17 caret left/right/up/down, 18 heart (matches Symbol::code).
    symbol: u32,
    use_vertex_color: f32,    // >0.5 to take each marker's color from `vcolors`
    tie_shift_px: f32,        // how far `ortho` sits below the exact mapping
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var<storage, read> points: array<vec2<f32>>;
// Per-vertex premultiplied RGBA (target encoding), one per point (silx per-point scatter
// colormap color). A 1-element placeholder when `use_vertex_color` is 0 (never
// sampled, but the binding must be present). Mirrors curve.wgsl's vcolors.
@group(0) @binding(2) var<storage, read> vcolors: array<vec4<f32>>;

// The points are already in the axes' scaled space (silx scales curves on
// the CPU), so the map to clip space is linear.
fn to_ndc(p: vec2<f32>) -> vec2<f32> {
    let clip = params.ortho * vec4<f32>(p, 0.0, 1.0);
    return clip.xy / clip.w;
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // This marker's per-point color (constant across the quad — flat would do,
    // but the six quad vertices all read the same `vcolors[inst]`).
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let inst = vid / 6u;

    // Quad corners in local space (two triangles); function-local `var` so the
    // dynamic index works on every backend.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vid % 6u];

    let half_vp = params.viewport_px * 0.5;
    let center_px = to_ndc(points[inst]) * half_vp;
    let pos_px = center_px + corner * params.half_size_px;

    // This marker's per-point color. `vcolors` is a 1-element placeholder when
    // per-vertex color is off, so clamp the index to the bound array length to
    // stay in-bounds (the fragment shader discards it via `use_vertex_color`).
    let ci = min(inst, arrayLength(&vcolors) - 1u);

    var out: VsOut;
    out.pos = vec4<f32>(pos_px / half_vp, 0.0, 1.0);
    // silx's symbol shaders read `gl_PointCoord`, whose y grows downward; the
    // clip-space corner's y grows upward, so flip it. Every asymmetric glyph
    // below (ticks, carets, heart, triangle) is written in that y-down frame.
    // The tie shift decides which pixels a quad covers; the glyph is still
    // sampled where GL samples it, or its hard thresholds see the shift.
    out.uv = vec2<f32>(corner.x, params.tie_shift_px / params.half_size_px - corner.y);
    out.color = vcolors[ci];
    return out;
}

// Signed cross-product edge test, for the triangle symbol.
fn edge(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    return (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
}

// silx's `alphaSymbol` (GLPlotCurve.py:612-745): per-pixel coverage in [0, 1].
// Symbols not yet ported return a hard 0/1.
// silx's local_smoothstep(edge0, edge1, x) (GLSL 1.20 has no reversed-edge smoothstep).
fn silx_smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn hard(inside: bool) -> f32 {
    return select(0.0, 1.0, inside);
}

fn alpha_symbol(uv: vec2<f32>) -> f32 {
    // Pixel-space offset from the marker center: silx's symbol shaders test
    // against fixed-pixel thresholds (`size * (coord - 0.5)` in GLPlotCurve.py),
    // which equals `half_size_px * uv` here since `marker_size = 2 * half_size_px`
    // and `coord - 0.5 = uv / 2`. Used by the stroke/caret symbols (8..17).
    let pix = uv * params.half_size_px;
    switch params.symbol {
        case 0u: { // circle
            return clamp(params.half_size_px * (1.0 - length(uv)), 0.0, 1.0);
        }
        case 1u: { // square (fills the whole quad)
            return 1.0;
        }
        case 2u: { // cross (X): near either diagonal
            let size = 2.0 * params.half_size_px;
            let pos = floor(size * (uv * 0.5 + 0.5)) + 0.5;
            let d1 = abs(pos.x - pos.y);
            let d2 = abs(pos.x + pos.y - size);
            return silx_smoothstep(1.5, 0.5, min(d1, d2));
        }
        case 3u: { // plus (+): horizontal or vertical bar
            return silx_smoothstep(1.5, 0.5, min(abs(pix.x), abs(pix.y)));
        }
        case 4u: { // upward triangle
            let a = vec2<f32>(0.0, -1.0);
            let b = vec2<f32>(-0.866, 0.5);
            let c = vec2<f32>(0.866, 0.5);
            let e1 = edge(uv, a, b);
            let e2 = edge(uv, b, c);
            let e3 = edge(uv, c, a);
            return hard((e1 >= 0.0 && e2 >= 0.0 && e3 >= 0.0)
                || (e1 <= 0.0 && e2 <= 0.0 && e3 <= 0.0));
        }
        case 5u: { // diamond (rotated square): silx |cx| + |cy| < 0.5
            return clamp(params.half_size_px * (1.0 - abs(uv.x) - abs(uv.y)), 0.0, 1.0);
        }
        case 6u: { // point: a small filled circle (size shrunk on the CPU side)
            return clamp(params.half_size_px * (1.0 - length(uv)), 0.0, 1.0);
        }
        case 7u: { // pixel: a single-pixel square (size set to 1px on the CPU side)
            return 1.0;
        }
        case 8u: { // vertical line: thin vertical stroke (silx |pix.x| <= 1)
            return silx_smoothstep(1.5, 0.5, abs(pix.x));
        }
        case 9u: { // horizontal line: thin horizontal stroke (silx |pix.y| <= 1)
            return silx_smoothstep(1.5, 0.5, abs(pix.y));
        }
        case 10u: { // tick left: horizontal stroke on the left half (silx pix.x <= 0.5)
            return select(silx_smoothstep(1.5, 0.5, abs(pix.y)), 0.0, pix.x > 0.5);
        }
        case 11u: { // tick right: horizontal stroke on the right half (silx pix.x >= -0.5)
            return select(silx_smoothstep(1.5, 0.5, abs(pix.y)), 0.0, pix.x < -0.5);
        }
        case 12u: { // tick up: vertical stroke on the upper half (silx pix.y <= 0.5)
            return select(silx_smoothstep(1.5, 0.5, abs(pix.x)), 0.0, pix.y > 0.5);
        }
        case 13u: { // tick down: vertical stroke on the lower half (silx pix.y >= -0.5)
            return select(silx_smoothstep(1.5, 0.5, abs(pix.x)), 0.0, pix.y < -0.5);
        }
        case 14u: { // caret left: open wedge, silx |pix.x| - |pix.y| >= -0.1, pix.x > 0.5
            let d = abs(pix.x) - abs(pix.y);
            return select(0.0, silx_smoothstep(-0.1, 0.1, d), d >= -0.1 && pix.x > 0.5);
        }
        case 15u: { // caret right: silx |pix.x| - |pix.y| >= -0.1, pix.x < 0.5
            let d = abs(pix.x) - abs(pix.y);
            return select(0.0, silx_smoothstep(-0.1, 0.1, d), d >= -0.1 && pix.x < 0.5);
        }
        case 16u: { // caret up: silx |pix.y| - |pix.x| >= -0.1, pix.y > 0.5
            let d = abs(pix.y) - abs(pix.x);
            return select(0.0, silx_smoothstep(-0.1, 0.1, d), d >= -0.1 && pix.y > 0.5);
        }
        case 17u: { // caret down: silx |pix.y| - |pix.x| >= -0.1, pix.y < 0.5
            let d = abs(pix.y) - abs(pix.x);
            return select(0.0, silx_smoothstep(-0.1, 0.1, d), d >= -0.1 && pix.y < 0.5);
        }
        case 18u: { // heart: silx cardioid SDF (GLPlotCurve.py HEART fragment).
            // silx's HEART: coord = (gl_PointCoord - 0.5) * 2 is our `uv`; the edge
            // is feathered with smoothstep(0.1, 0.001, r - d) over ~0.4 px.
            var p = uv * 0.75;
            p.y = p.y + 0.25;
            let a = atan2(p.x, -p.y) / 3.141593;
            let r = length(p);
            let h = abs(a);
            let d = (13.0 * h - 22.0 * h * h + 10.0 * h * h * h) / (6.0 - 5.0 * h);
            return silx_smoothstep(0.1, 0.001, clamp(r - d, 0.0, 1.0));
        }
        default: {
            return hard(dot(uv, uv) <= 1.0);
        }
    }
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let a = alpha_symbol(in.uv);
    if (a <= 0.0) {
        discard;
    }
    // Per-point scatter color when set (silx Scatter colormap RGBA, with any
    // per-point alpha already baked in on the CPU side), else the uniform color.
    return a * select(params.color, in.color, params.use_vertex_color > 0.5);
}
