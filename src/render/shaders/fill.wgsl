// Fill shader: fill the band between a data-space polyline and its baseline.
//
// A non-instanced draw of 6 * (segment count) vertices builds two triangles per
// segment — a quad whose top edge is the curve (points[seg], points[seg+1]) and
// whose bottom edge is the baseline at the same x (baseline[seg], baseline[seg
// +1]), split into a bow tie where the two cross. Unlike the line, there is no pixel-space expansion: the vertices are the
// data coordinates themselves, transformed straight to clip space. Drawn before
// the line so the stroke sits on top of its own fill (silx fill, §13 B1).

struct Params {
    ortho: mat4x4<f32>,
    color: vec4<f32>,        // premultiplied RGBA (target encoding)
};

@group(0) @binding(0) var<storage, read> params: Params;
@group(0) @binding(1) var<storage, read> points: array<vec2<f32>>;
@group(0) @binding(2) var<storage, read> baseline: array<f32>;

// Tested on the bits: a comparison such as `v != v` may be optimized away.
fn is_nan(v: f32) -> bool {
    return (bitcast<u32>(v) & 0x7fffffffu) > 0x7f800000u;
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let seg = vid / 6u;
    let corner = vid % 6u;

    // Per-corner endpoint selector (0 = segment start, 1 = end) and whether the
    // corner is on the baseline (1) or the curve (0), for the two triangles
    // (curve0, base0, curve1) and (curve1, base0, base1).
    var endpoint = array<u32, 6>(0u, 0u, 1u, 1u, 0u, 1u);
    var is_base = array<u32, 6>(0u, 1u, 0u, 0u, 1u, 1u);

    let ep = endpoint[corner];
    let a = points[seg];
    let b = points[seg + 1u];
    // Clamp guards the 1-element placeholder bound when a curve is not filled.
    let last = arrayLength(&baseline) - 1u;
    let pt = points[seg + ep];
    var at = vec2<f32>(pt.x, select(pt.y, baseline[min(seg + ep, last)], is_base[corner] == 1u));

    // silx _Fill2D splits at NaN: a segment touching one is not filled, so all
    // six corners collapse, the triangle without that endpoint included.
    if (is_nan(a.x) || is_nan(a.y) || is_nan(b.x) || is_nan(b.y)) {
        return vec4<f32>(0.0);
    }

    // Where the segment crosses the baseline, silx's two triangles overlap and
    // its stencil leaves the overlap empty. What stays is a bow tie: corners 2
    // (end of the first triangle) and 4 (start of the second) move to the
    // crossing.
    let d0 = a.y - baseline[min(seg, last)];
    let d1 = b.y - baseline[min(seg + 1u, last)];
    let crosses = (d0 < 0.0 && d1 > 0.0) || (d0 > 0.0 && d1 < 0.0);
    if (crosses && (corner == 2u || corner == 4u)) {
        at = mix(a, b, d0 / (d0 - d1));
    }

    // Curve and baseline are already in the axes' scaled space.
    return params.ortho * vec4<f32>(at, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return params.color;
}
