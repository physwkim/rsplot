// Coverage of one pixel of a silx GL_LINE_SMOOTH line, `dist` px off its
// centre. silx only requests the smoothing (GLPlotCurve.py:457,490); the
// steps are a raw-GL measurement on the reference driver (NVIDIA 620.70.06):
// the covered area in 16 steps, under 1/16 left blank.
fn gl_line_coverage(half_width_px: f32, dist: f32) -> f32 {
    let area = clamp(half_width_px + 0.5 - abs(dist), 0.0, 1.0);
    let step16 = min(floor(area * 16.0), 15.0);
    return (step16 + 0.5 * step(8.0, step16)) / 15.5;
}


// Up to this width a smooth line keeps the ends of an aliased one (same driver).
const GL_THIN_LINE_PX: f32 = 2.0;

// How far past its endpoints the quad of such a line must reach to hold every
// pixel gl_thin_line_end_covers accepts.
fn gl_line_end_reach(half_width_px: f32) -> f32 {
    return select(0.0, half_width_px + 2.0, 2.0 * half_width_px <= GL_THIN_LINE_PX);
}

// Whether the line from `a` to `b` draws the pixel centred on `p`. A thin line
// takes whole columns (rows if y-major): those whose pixel diamond the centre
// line leaves after `a` and no later than `b`. A wider one ends with its quad.
fn gl_line_end_covers(half_width_px: f32, a: vec2<f32>, b: vec2<f32>, p: vec2<f32>) -> bool {
    if (2.0 * half_width_px > GL_THIN_LINE_PX) {
        return true;
    }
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
