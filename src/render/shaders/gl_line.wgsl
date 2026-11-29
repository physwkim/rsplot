// Coverage of one pixel of a silx GL_LINE_SMOOTH line, `dist` px off its
// centre. silx only requests the smoothing (GLPlotCurve.py:457,490); the
// steps are a raw-GL measurement on the reference driver (NVIDIA 620.70.06):
// the covered area in 16 steps, under 1/16 left blank.
fn gl_line_coverage(half_width_px: f32, dist: f32) -> f32 {
    let area = clamp(half_width_px + 0.5 - abs(dist), 0.0, 1.0);
    let step16 = min(floor(area * 16.0), 15.0);
    return (step16 + 0.5 * step(8.0, step16)) / 15.5;
}

