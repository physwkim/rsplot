//! Curves on log10 and asinh axes are drawn where silx's OpenGL backend puts
//! their vertices: scaled on the CPU in the data's float width, offset by the
//! scaled minimum and stored in float32 (`BackendOpenGL.addCurve`,
//! `GLPlotCurve2D`). Data far from zero, zoomed in, tells this apart from
//! scaling float32 coordinates in the shader. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32};
use rsplot::{CurveSpec, DataPrecision, ErrorBars, LineStyle, PlotWidget, Scale, Symbol, YAxis};

const W: usize = 400;
const H: usize = 300;
/// Data sit this far from zero, spanning about 1e-4 of it.
const BASE: f64 = 1e6;
const STEPS: [f64; 5] = [0.0, 30.0, 60.0, 90.0, 120.0];
const LIMITS: (f64, f64) = (BASE - 20.0, BASE + 140.0);

struct Shot {
    raw: Vec<u8>,
    plot: Rc<RefCell<PlotWidget>>,
}

impl Shot {
    fn to_px(&self, x: f64, y: f64) -> [f64; 2] {
        let p = self.plot.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
        [f64::from(p.x), f64::from(p.y)]
    }
    fn rgb(&self, col: usize, row: usize) -> [f64; 3] {
        let i = (row * W + col) * 4;
        [0, 1, 2].map(|c| f64::from(self.raw[i + c]))
    }
    /// Red coverage (0..1) of a pixel.
    fn red(&self, col: usize, row: usize) -> f64 {
        let [r, g, _] = self.rgb(col, row);
        (r - g) / 255.0
    }
    /// White coverage (0..1) over the dark background (darkest channel 16):
    /// error bars draw in the data foreground, white past a black foreground.
    fn white(&self, col: usize, row: usize) -> f64 {
        let least = self.rgb(col, row).into_iter().fold(f64::MAX, f64::min);
        ((least - 16.0) / (255.0 - 16.0)).clamp(0.0, 1.0)
    }
    /// The coverage-weighted centre of the pixels whose centres lie within
    /// `half` columns and rows of `at`.
    fn centroid(
        &self,
        at: [f64; 2],
        half: [f64; 2],
        cov: fn(&Self, usize, usize) -> f64,
    ) -> [f64; 2] {
        let range = |c: f64, h: f64| (c - 0.5 - h).ceil() as usize..=(c - 0.5 + h).floor() as usize;
        let (mut sw, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for row in range(at[1], half[1]) {
            for col in range(at[0], half[0]) {
                let w = cov(self, col, row);
                sw += w;
                sx += w * (col as f64 + 0.5);
                sy += w * (row as f64 + 0.5);
            }
        }
        assert!(sw > 0.5, "nothing drawn near {at:?}");
        [sx / sw, sy / sw]
    }
}

fn shot(x: Scale, y: Scale, x_limits: (f64, f64), y_limits: (f64, f64), spec: CurveSpec) -> Shot {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let dark = Color32::from_rgb(16, 16, 24);
    plot.set_background_colors(dark, dark);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_x_scale(x);
    plot.set_y_scale(y);
    plot.add_curve_spec(spec);
    plot.set_graph_x_limits(x_limits.0, x_limits.1);
    plot.set_graph_y_limits(y_limits.0, y_limits.1, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(W as f32, H as f32))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let raw = harness.render().expect("headless wgpu render").into_raw();
    Shot { raw, plot: app }
}

/// silx `axis_scale.revert`.
fn revert(scale: Scale, v: f64) -> f64 {
    match scale {
        Scale::Linear => v,
        Scale::Log10 => 10f64.powf(v),
        Scale::Asinh => v.sinh(),
    }
}

/// One axis of float64 data as GL stores it, back in the axis' scaled space:
/// the scaled data less its minimum, in float32, plus that minimum
/// (GLPlotCurve.py:1194-1204).
fn gl_f64(scale: Scale, v: &[f64]) -> Vec<f64> {
    let s: Vec<f64> = v.iter().map(|&v| scale.apply(v)).collect();
    let min = s.iter().copied().fold(f64::INFINITY, f64::min);
    s.iter()
        .map(|&s| min + f64::from((s - min) as f32))
        .collect()
}

/// One axis of float32 data as GL stores it: scaled in float32, no offset.
fn gl_f32(scale: Scale, v: &[f64]) -> Vec<f64> {
    v.iter()
        .map(|&v| f64::from(scale.apply(f64::from(v as f32)) as f32))
        .collect()
}

/// Circle markers, whose antialiased edge puts their centroid between
/// pixels, at every vertex sit on GL's stored vertices to within `0.25` px;
/// a float32 log10 of the raw coordinate leaves several pixels.
fn markers_sit_on_gl_vertices(xs: Scale, ys: Scale, precision: DataPrecision) {
    let x: Vec<f64> = STEPS.iter().map(|s| BASE + s).collect();
    let y = x.clone();
    let (x_limits, y_limits) = (LIMITS, LIMITS);
    let gl = |scale, v: &[f64]| match precision {
        DataPrecision::F64 => gl_f64(scale, v),
        DataPrecision::F32 { .. } => gl_f32(scale, v),
    };
    let (gx, gy) = (gl(xs, &x), gl(ys, &y));
    let mut spec = CurveSpec::new(&x, &y, Color32::RED);
    spec.line_style = LineStyle::None;
    spec.symbol = Some(Symbol::Circle);
    spec.symbol_size = 10.0;
    spec.precision = precision.clone();
    let s = shot(xs, ys, x_limits, y_limits, spec);
    for i in 0..x.len() {
        let want = s.to_px(revert(xs, gx[i]), revert(ys, gy[i]));
        let got = s.centroid(want, [10.0; 2], Shot::red);
        let err = (got[0] - want[0]).hypot(got[1] - want[1]);
        assert!(
            err < 0.25,
            "{xs:?}/{ys:?} {precision:?} vertex {i}: drawn at {got:?}, GL at {want:?}"
        );
    }
}

#[test]
fn markers_on_linear_axes_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Linear, Scale::Linear, DataPrecision::F64);
}

#[test]
fn markers_on_log_x_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Log10, Scale::Linear, DataPrecision::F64);
}

#[test]
fn markers_on_log_y_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Linear, Scale::Log10, DataPrecision::F64);
}

#[test]
fn markers_on_log_xy_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Log10, Scale::Log10, DataPrecision::F64);
}

#[test]
fn float32_markers_on_log_xy_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Log10, Scale::Log10, DataPrecision::f32());
}

#[test]
fn markers_on_asinh_x_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Asinh, Scale::Linear, DataPrecision::F64);
}

#[test]
fn markers_on_asinh_y_sit_on_gl_vertices() {
    markers_sit_on_gl_vertices(Scale::Linear, Scale::Asinh, DataPrecision::F64);
}

/// A flat line on a log y axis: GL's stored y of the data, which is its
/// minimum, so exact.
fn flat_log_y_curve(spec: impl FnOnce(&mut CurveSpec)) -> (Shot, f64) {
    let (x, y) = ([-1.0, 1.0], [BASE + 60.0; 2]);
    let mut c = CurveSpec::new(&x, &y, Color32::RED);
    spec(&mut c);
    let s = shot(Scale::Linear, Scale::Log10, (-1.0, 1.0), LIMITS, c);
    let row = s.to_px(0.0, BASE + 60.0)[1];
    (s, row)
}

#[test]
fn line_on_log_y_sits_on_gl_vertices() {
    let (s, row) = flat_log_y_curve(|c| c.line_width = 3.0);
    let at = [s.to_px(0.0, BASE)[0], row];
    let got = s.centroid(at, [8.0; 2], Shot::red)[1];
    assert!((got - row).abs() < 0.25, "line at row {got}, GL at {row}");
}

#[test]
fn fill_on_log_y_reaches_gl_vertices_and_the_axis_bottom() {
    let (s, row) = flat_log_y_curve(|c| {
        c.line_style = LineStyle::None;
        c.fill = true;
    });
    let col = s.to_px(0.0, BASE)[0] as usize;
    // A baseline of 0 is log10 -38 (GLPlotCurve.py:1213-1215): far below.
    // Probed between the x ticks, which reach into the bottom rows.
    let below = s.to_px(0.25, LIMITS.0 + 1.0).map(|v| v as usize);
    let inside = s.red(below[0], below[1]);
    assert!(inside > 0.2, "fill below the curve: coverage {inside}");
    // The top edge: rows above it uncovered, below it covered.
    let top = (row - 10.0) as usize;
    let edge = top as f64
        + (top..top + 20)
            .map(|r| 1.0 - s.red(col, r) / inside)
            .sum::<f64>();
    assert!(
        (edge - row).abs() < 0.75,
        "fill edge at row {edge}, GL at {row}"
    );
}

#[test]
fn y_error_caps_on_log_y_sit_on_gl_ends() {
    let (x, y, e) = ([0.0], [BASE + 60.0], 40.0);
    let mut c = CurveSpec::new(&x, &y, Color32::RED);
    c.line_style = LineStyle::None;
    c.y_error = Some(ErrorBars::Symmetric(e));
    let s = shot(Scale::Linear, Scale::Log10, (-1.0, 1.0), LIMITS, c);
    // GL: float32 scaled extents, the offset at the low end, float32 ends
    // (BackendOpenGL.py:1003-1019, GLPlotCurve.py:1182-1204, 1047-1062).
    let v = y[0].log10();
    let minus = (v - (y[0] - e).log10()) as f32;
    let plus = ((y[0] + e).log10() - v) as f32;
    let offset = v - f64::from(minus);
    let stored = (v - offset) as f32;
    for end in [stored - minus, stored + plus] {
        let want = s.to_px(0.0, revert(Scale::Log10, offset + f64::from(end)));
        // The cap beside the bar, clear of the bar itself.
        for side in [-3.0, 3.0] {
            let got = s.centroid([want[0] + side, want[1]], [0.5, 6.0], Shot::white)[1];
            assert!(
                (got - want[1]).abs() < 0.25,
                "cap at row {got}, GL at {}",
                want[1]
            );
        }
    }
}
