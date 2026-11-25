//! A solid curve's edge falls off over 1 px linearly, as silx's GL_LINE_SMOOTH
//! does, so a column through a horizontal line sums to exactly its width in
//! pixels (points at 96 dpi) (a wider ramp would add its extra feather to the sum). Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Sum of red coverage down the column through the middle of a horizontal red
/// line of `width`, with the line centred at data `y`.
fn column_coverage(width: f32, y: f64) -> f32 {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let ys = [y, y];
    let mut spec = CurveSpec::new(&[0.1, 0.9], &ys, Color32::RED);
    spec.line_width = width;
    plot.add_curve_spec(spec);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let c = app.borrow().data_to_pixel(0.5, y, YAxis::Left).unwrap();
    let col = c.x.round() as usize;
    let row = c.y.round() as i64;
    (row - 20..row + 20)
        .map(|r| {
            let i = (r as usize * W + col) * 4;
            (f32::from(raw[i]) - f32::from(raw[i + 1])) / 255.0
        })
        .sum()
}

#[test]
fn line_edge_is_a_one_pixel_linear_ramp() {
    // Several sub-pixel phases of the line centre; each must sum to the width.
    for width in [2.0_f32, 3.0] {
        for y in [0.5, 0.503, 0.507, 0.51] {
            let sum = column_coverage(width, y);
            let want = width * 4.0 / 3.0; // points at 96 dpi
            assert!(
                (sum - want).abs() < 0.2,
                "width {width} pt at y {y}: column coverage {sum}, want {want}"
            );
        }
    }
}
