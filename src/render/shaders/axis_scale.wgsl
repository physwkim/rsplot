// Axis scale transform shared by the 2D plot shaders (prepended to each at
// load time). Codes match `core::transform::Scale::shader_code` and silx
// `GLPlotImage._SHADER_AXIS_SCALES`: 0 linear, 1 log10, 2 asinh. Must agree with
// `Scale::apply` so chrome and shaders place data identically.

// 1 / ln(10), to turn the natural log into log10.
const AXIS_INV_LN10: f32 = 0.4342944819032518;

fn axis_apply_one(v: f32, code: u32) -> f32 {
    if (code == 1u) {
        return log(v) * AXIS_INV_LN10;
    } else if (code == 2u) {
        return asinh(v);
    }
    return v;
}

fn axis_revert_one(v: f32, code: u32) -> f32 {
    if (code == 1u) {
        return pow(10.0, v);
    } else if (code == 2u) {
        return sinh(v);
    }
    return v;
}

// Data coordinate -> the affine space the ortho matrix expects.
fn axis_apply(p: vec2<f32>, codes: vec2<u32>) -> vec2<f32> {
    return vec2<f32>(axis_apply_one(p.x, codes.x), axis_apply_one(p.y, codes.y));
}

// Inverse of `axis_apply` (silx GLPlotImage fragTransform).
fn axis_revert(p: vec2<f32>, codes: vec2<u32>) -> vec2<f32> {
    return vec2<f32>(axis_revert_one(p.x, codes.x), axis_revert_one(p.y, codes.y));
}
