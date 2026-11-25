//! Headless wgpu readback proving a solid curve has **no joins and no caps**:
//! silx draws a `GL_LINE_STRIP` with `GL_LINE_SMOOTH` (GLPlotCurve.py:402-493),
//! so the ends are butt and a sharp turn leaves its outer wedge empty. Both
//! tests locate the geometry via the widget's cached `data_to_pixel`, then probe
//! individual framebuffer pixels. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;
/// Line width in physical pixels; the round join/cap disc has this diameter, so
/// its radius (the nominal half-width) is `HALF`.
const WIDTH: f32 = 24.0;
const HALF: f32 = WIDTH / 2.0;

/// A saturated-red pixel: the curve color. White background, black axes/text and
/// grey grid are all unsaturated or not red-dominant, so only the line registers.
fn is_red(px: [u8; 4]) -> bool {
    px[0] > 150 && px[1] < 100 && px[2] < 100
}

/// Render one solid red curve of [`WIDTH`] over the pinned view `x,y ∈ [0,1]`,
/// returning the raw RGBA framebuffer and the `data_to_pixel` projection of each
/// `probe` data point (the cached display transform after rendering).
fn render_curve(x: &[f64], y: &[f64], probes: &[(f64, f64)]) -> (Vec<u8>, Vec<Pos2>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut plot = PlotWidget::new(&rs, 0);
    let mut spec = CurveSpec::new(x, y, Color32::RED);
    spec.line_width = WIDTH;
    plot.add_curve_spec(spec);

    // Pin the view to the data extent and drop the colorbar so nothing but the
    // curve is red in the data area.
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);

    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });

    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw().to_vec();

    let projected = probes
        .iter()
        .map(|&(px, py)| {
            app.borrow()
                .data_to_pixel(px, py, YAxis::Left)
                .expect("display transform cached after render")
        })
        .collect();
    (raw, projected)
}

/// The RGBA pixel at framebuffer position `(x, y)` (rounded). Panics if the probe
/// falls outside the frame, so a mislocated probe fails loudly rather than
/// silently reading the wrong pixel.
fn pixel_at(raw: &[u8], x: f32, y: f32) -> [u8; 4] {
    let col = x.round() as i64;
    let row = y.round() as i64;
    assert!(
        col >= 0 && (col as usize) < W && row >= 0 && (row as usize) < H,
        "probe ({x:.1},{y:.1}) is outside the {W}x{H} frame"
    );
    let i = (row as usize * W + col as usize) * 4;
    [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]
}

#[test]
fn solid_curve_has_butt_ends() {
    let (raw, p) = render_curve(&[0.2, 0.8], &[0.5, 0.5], &[(0.2, 0.5)]);
    let e0 = p[0];
    assert!(
        is_red(pixel_at(&raw, e0.x + 6.0, e0.y)),
        "the line body must be red"
    );
    // A round cap would paint this pixel inside the disc; a butt end is empty.
    let tip = pixel_at(&raw, e0.x - (HALF - 3.0), e0.y);
    assert!(
        !is_red(tip),
        "the line end must be butt, no cap: tip={tip:?}"
    );
}

#[test]
fn solid_curve_has_no_join_at_turns() {
    let (raw, p) = render_curve(&[0.3, 0.7, 0.7], &[0.3, 0.3, 0.7], &[(0.7, 0.3)]);
    let v = p[0];
    // Outer wedge of the turn: only a join disc could fill it.
    let wedge = pixel_at(&raw, v.x + 8.0, v.y + 8.0);
    assert!(
        !is_red(wedge),
        "no join: outer wedge stays empty: wedge={wedge:?}"
    );
}
