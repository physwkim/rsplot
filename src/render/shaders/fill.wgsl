// Fill shader: fill the band between a data-space polyline and its baseline.
//
// A non-instanced draw of 6 * (segment count) vertices builds two triangles per
// segment — a quad whose top edge is the curve (points[seg], points[seg+1]) and
// whose bottom edge is the baseline at the same x (baseline[seg], baseline[seg
// +1]), split into a bow tie where the two cross. Unlike the line, there is no pixel-space expansion: the vertices are the
// data coordinates themselves, transformed straight to clip space. Drawn before
// the line so the stroke sits on top of its own fill (silx fill, §13 B1).
//
// silx fills those triangles under GL_INVERT, so a pixel covered twice stays
// empty. Segments of a curve with non-decreasing x cannot cover each other, and
// `fs_main` draws them straight to the target. Any other curve is first drawn by
// `fs_parity` into a mask whose blend inverts it per triangle, which
// `vs_composite`/`fs_composite` then paint in the fill colour.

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

// The source the parity blend `src * (1 - dst) + dst * (1 - src)` inverts with.
@fragment
fn fs_parity() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

// The parity mask, one texel per data-area pixel.
@group(0) @binding(3) var mask: texture_2d<f32>;

struct Composite {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One triangle covering the data area.
@vertex
fn vs_composite(@builtin(vertex_index) vid: u32) -> Composite {
    let ndc = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u)) * 2.0 - 1.0;
    return Composite(vec4<f32>(ndc, 0.0, 1.0), vec2<f32>(0.5 + 0.5 * ndc.x, 0.5 - 0.5 * ndc.y));
}

@fragment
fn fs_composite(in: Composite) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.uv * vec2<f32>(textureDimensions(mask)));
    return params.color * textureLoad(mask, texel, 0).r;
}
