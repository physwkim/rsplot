//! silx `deduce_baseline` puts a log-y fill baseline of 0 (or below) at -38 in
//! log space, so the fill reaches the bottom of the plot (GLPlotCurve.py:1213).
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn log_y_fill_with_zero_baseline_reaches_the_bottom() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let mut spec = CurveSpec::new(&[1.0, 9.0], &[10.0, 10.0], Color32::RED);
    spec.fill = true;
    plot.add_curve_spec(spec);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_auto_reset_zoom(false);
    plot.set_y_log(true);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(1.0, 100.0, YAxis::Left);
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
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    // Just above the bottom edge of the plot, mid-way between the two points.
    let x = area.center().x as usize;
    let y = (area.max.y - 3.0) as usize;
    let i = (y * W + x) * 4;
    assert!(
        raw[i] > 200 && raw[i + 1] < 100,
        "fill missing near the bottom: rgb = {:?}",
        &raw[i..i + 3]
    );
}
