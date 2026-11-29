// The pixels of a silx GL_LINE_SMOOTH line. silx only requests the smoothing
// (GLPlotCurve.py:457,490); every rule here is a raw-GL measurement on the
// reference driver (NVIDIA 620.70.06).

// Coverage across the line, `dist` px off its centre: the covered area in 16
// steps, under 1/16 left blank.
fn gl_cross_coverage(half_width_px: f32, dist: f32) -> f32 {
    let area = clamp(half_width_px + 0.5 - abs(dist), 0.0, 1.0);
    let step16 = min(floor(area * 16.0), 15.0);
    return (step16 + 0.5 * step(8.0, step16)) / 15.5;
}

// Up to this width a smooth line keeps the ends of an aliased one.
const GL_THIN_LINE_PX: f32 = 2.0;

// A wider line reaches this far past each endpoint, covered by area in 16ths.
const GL_WIDE_LINE_END_PX: f32 = 0.125;

// How far past its endpoints a line's quad must reach to hold every pixel
// gl_line_coverage fills.
fn gl_line_end_reach(half_width_px: f32) -> f32 {
    return select(1.0, half_width_px + 2.0, 2.0 * half_width_px <= GL_THIN_LINE_PX);
}

// Whether a thin line from `a` to `b` draws the pixel centred on `p`. It takes
// whole columns (rows if y-major): those whose pixel diamond the centre line
// leaves after `a` and no later than `b`.
fn gl_thin_line_end_covers(a: vec2<f32>, b: vec2<f32>, p: vec2<f32>) -> bool {
    let x_major = abs(b.x - a.x) >= abs(b.y - a.y);
    let a2 = select(a.yx, a, x_major);
    let b2 = select(b.yx, b, x_major);
    let p2 = select(p.yx, p, x_major);
    let along = sign(b2.x - a2.x);
    // Minor-axis step per pixel travelled, in [-1, 1].
    let m = (b2.y - a2.y) / abs(b2.x - a2.x);
    // The centre line's offset in this column from the centre of its pixel.
    let d = fract(a2.y + m * along * (p2.x - a2.x) - p2.y + 0.5) - 0.5;
    var u: f32;
    if (d >= -0.5 * m) {
        u = (0.5 - d) / (1.0 + m);
    } else {
        u = (0.5 + d) / (1.0 - m);
    }
    let leaves = along * p2.x + u;
    return along * a2.x < leaves && leaves <= along * b2.x;
}

// Coverage of the pixel centred on `p`, `dist` px off the centre of the line
// from `a` to `b`.
fn gl_line_coverage(half_width_px: f32, a: vec2<f32>, b: vec2<f32>, p: vec2<f32>, dist: f32) -> f32 {
    let across = gl_cross_coverage(half_width_px, dist);
    if (2.0 * half_width_px <= GL_THIN_LINE_PX) {
        return select(0.0, across, gl_thin_line_end_covers(a, b, p));
    }
    let len = length(b - a);
    let s = dot(p - a, b - a) / max(len, 1e-6);
    let inside = min(s + 0.5, len + GL_WIDE_LINE_END_PX) - max(s - 0.5, -GL_WIDE_LINE_END_PX);
    let step16 = round(clamp(inside, 0.0, 1.0) * 16.0);
    return across * select(step16 / 15.5, 1.0, step16 >= 16.0);
}
