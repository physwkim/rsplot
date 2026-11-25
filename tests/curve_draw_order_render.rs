//! silx GL draws each curve completely (fill, error bars, line, symbols) in add
//! order, so a filled curve added later covers an earlier curve's line.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Baseline, CurveSpec, PlotWidget, YAxis};

#[test]
fn later_filled_curve_covers_earlier_curve_line() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let (x, y1, y2) = ([0.0, 10.0], [5.0, 5.0], [8.0, 8.0]);
    let mut line = CurveSpec::new(&x, &y1, Color32::from_rgb(0, 0, 255));
    line.line_width = 8.0;
    plot.add_curve_spec(line);
    let mut fill = CurveSpec::new(&x, &y2, Color32::from_rgb(255, 0, 0));
    fill.fill = true;
    fill.baseline = Baseline::Scalar(0.0);
    plot.add_curve_spec(fill);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);

    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let area = app.borrow().plot_bounds_in_pixels().expect("data area");
    let (x, y) = (
        area.center().x as usize,
        (area.bottom() - area.height() * 0.5) as usize,
    );
    let i = (y * 400 + x) * 4;
    let p = &image.as_raw()[i..i + 4];
    assert!(
        p[2] < 100,
        "earlier curve's blue line shows through the later fill: {p:?}"
    );
}
